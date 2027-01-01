//! Offline stash wire contract: credentials, envelope framing, and relay JSON.
//!
//! The relay stores opaque bytes and knows nothing about Mizar. A pairing derives
//! a content key the relay never sees and a pull credential it compares. Each
//! envelope binds its ciphertext to the room, both identities, the relay bundle
//! id, and the creation time through the AAD string.
//!
//! The cross-language ground truth is `protocol/fixtures/stash/vectors.json`.
//! Derivation or framing drift on either side produces envelopes that silently
//! fail to open, so the literal fixture vectors are pinned in the tests below.

use std::collections::BTreeMap;

use crate::aead::{aead_open, aead_seal};
use crate::hash::{hkdf_sha256, sha256};
use crate::json::{parse_json, JsonValue};
use crate::secret::{wipe, wipe_string};

/// HKDF info string mixed into the content key.
pub const STASH_KEY_INFO: &str = "mizar/offline-stash/v1";

/// Prefix inside the pull credential's hash.
pub const STASH_CRED_PREFIX: &str = "mizar/offline-stash/cred:v1";

/// The only envelope version this build understands.
pub const STASH_ENVELOPE_VERSION: u8 = 1;

/// Version and reserved header bytes before the nonce.
pub const STASH_HEADER_BYTES: usize = 2;

/// Nonce width fixed by ChaCha20-Poly1305's IETF framing.
pub const STASH_NONCE_BYTES: usize = 12;

/// Poly1305 authentication tag width.
pub const STASH_TAG_BYTES: usize = 16;

/// Why a stash envelope or pull response was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StashError {
    /// The envelope is shorter than header plus nonce plus tag, or the nonce
    /// handed to `seal` is not twelve bytes.
    MalformedEnvelope,
    /// The version byte is not [`STASH_ENVELOPE_VERSION`].
    UnsupportedVersion,
    /// The AEAD seal did not verify for this key and AAD.
    AuthenticationFailed,
    /// The pull response body does not match the relay's JSON contract.
    MalformedResponse,
}

impl std::fmt::Display for StashError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MalformedEnvelope => formatter.write_str("malformed stash envelope"),
            Self::UnsupportedVersion => formatter.write_str("unsupported stash envelope version"),
            Self::AuthenticationFailed => formatter.write_str("stash authentication failed"),
            Self::MalformedResponse => formatter.write_str("malformed stash response"),
        }
    }
}

impl std::error::Error for StashError {}

/// The two values one pairing gives the stash, and the room they belong to.
///
/// `key` decrypts; `cred` identifies this phone to the relay. The relay holds a
/// copy of `cred` (the desktop registered it) and never the key, and `cred`
/// cannot be turned back into the pairing token.
#[derive(Clone, Eq, PartialEq)]
pub struct StashCredentials {
    /// The relay room, taken from the pairing's relay base URL.
    pub room: String,
    /// `SHA-256(token)`, lowercase hex. The same digest the desktop stores.
    pub token_hash: String,
    /// The 32-byte content key.
    pub key: [u8; 32],
    /// The pull credential the relay compares.
    pub cred: String,
}

impl std::fmt::Debug for StashCredentials {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StashCredentials")
            .field("room", &self.room)
            .field("token_hash", &"<redacted>")
            .field("key", &"<redacted>")
            .field("cred", &"<redacted>")
            .finish()
    }
}

impl Drop for StashCredentials {
    fn drop(&mut self) {
        wipe(&mut self.key);
        wipe_string(&mut self.token_hash);
        wipe_string(&mut self.cred);
    }
}

impl StashCredentials {
    /// Derive the two values from a plaintext pairing token and relay room.
    ///
    /// Returns `None` when either input is empty. HKDF runs over the hex digest
    /// of the token, not the token itself, because the desktop only holds the
    /// digest. The digest is UTF-8 bytes, the salt is the room's UTF-8 bytes.
    pub fn derive(device_token: &str, room: &str) -> Option<Self> {
        if device_token.is_empty() || room.is_empty() {
            return None;
        }
        let token_hash = sha256_hex(device_token);
        let mut key = [0u8; 32];
        hkdf_sha256(
            token_hash.as_bytes(),
            room.as_bytes(),
            STASH_KEY_INFO.as_bytes(),
            &mut key,
        );
        let mut cred_input = format!("{STASH_CRED_PREFIX}{token_hash}{room}");
        let cred = sha256_hex(&cred_input);
        wipe_string(&mut cred_input);
        let credentials = Self {
            room: room.to_string(),
            token_hash,
            key,
            cred,
        };
        wipe(&mut key);
        Some(credentials)
    }

    /// Derive from a pairing's relay base URL, parsing the room out of it.
    pub fn from_relay_base_url(relay_base_url: &str, device_token: &str) -> Option<Self> {
        let room = room_from_relay_base_url(relay_base_url)?;
        Self::derive(device_token, &room)
    }
}

/// SHA-256 as 64 lowercase hex characters.
pub fn sha256_hex(text: &str) -> String {
    let digest = sha256(text.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// The room at the end of a relay base URL.
///
/// The relay hands out bases of the shape `https://host/r/ROOM`, and the room is
/// the last non-empty path component. Trailing slashes are tolerated because a
/// stored base URL is whatever the pairing wrote down. Query and fragment are
/// not part of the path.
pub fn room_from_relay_base_url(relay_base_url: &str) -> Option<String> {
    if relay_base_url.is_empty()
        || relay_base_url.starts_with(char::is_whitespace)
        || relay_base_url.ends_with(char::is_whitespace)
        || relay_base_url.chars().any(char::is_control)
    {
        return None;
    }
    let without_fragment = relay_base_url
        .split_once('#')
        .map(|(head, _)| head)
        .unwrap_or(relay_base_url);
    let without_query = without_fragment
        .split_once('?')
        .map(|(head, _)| head)
        .unwrap_or(without_fragment);
    let path = if let Some((scheme, rest)) = without_query.split_once("://") {
        if scheme.is_empty()
            || !scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            return None;
        }
        match rest.find('/') {
            Some(index) => &rest[index..],
            None => "",
        }
    } else {
        without_query
    };
    let decoded = percent_decode_path(path);
    let last = decoded.split('/').rfind(|part| !part.is_empty())?;
    if last.is_empty() {
        None
    } else {
        Some(last.to_string())
    }
}

fn percent_decode_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
            {
                out.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The AAD one envelope is bound to.
///
/// The separator and the order are the wire: an envelope opened with a
/// different string fails authentication rather than decrypting to the wrong
/// bundle. `created_at` is decimal epoch milliseconds.
pub fn envelope_aad(
    room: &str,
    host_id: &str,
    device_id: &str,
    bundle_id: &str,
    created_at: i64,
) -> String {
    format!("v1|{room}|{host_id}|{device_id}|{bundle_id}|{created_at}")
}

/// Seal one plaintext into an envelope.
///
/// Layout: `[1 byte version][1 byte reserved][12 byte nonce][ciphertext || 16 byte tag]`.
/// The reserved byte is written as zero. Returns
/// [`StashError::MalformedEnvelope`] when `nonce` is not twelve bytes.
pub fn seal_envelope(
    plaintext: &[u8],
    key: &[u8; 32],
    nonce: &[u8],
    aad: &str,
) -> Result<Vec<u8>, StashError> {
    if nonce.len() != STASH_NONCE_BYTES {
        return Err(StashError::MalformedEnvelope);
    }
    let nonce: [u8; STASH_NONCE_BYTES] = nonce
        .try_into()
        .map_err(|_| StashError::MalformedEnvelope)?;
    let sealed = aead_seal(key, &nonce, aad.as_bytes(), plaintext);
    let mut out = Vec::with_capacity(STASH_HEADER_BYTES + STASH_NONCE_BYTES + sealed.len());
    out.push(STASH_ENVELOPE_VERSION);
    out.push(0);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Open one envelope.
///
/// The version byte is checked before authentication so an unknown version can
/// be skipped without a key. The reserved byte is deliberately not read.
pub fn open_envelope(envelope: &[u8], key: &[u8; 32], aad: &str) -> Result<Vec<u8>, StashError> {
    if envelope.len() < STASH_HEADER_BYTES + STASH_NONCE_BYTES + STASH_TAG_BYTES {
        return Err(StashError::MalformedEnvelope);
    }
    if envelope[0] != STASH_ENVELOPE_VERSION {
        return Err(StashError::UnsupportedVersion);
    }
    let nonce: [u8; STASH_NONCE_BYTES] = envelope
        [STASH_HEADER_BYTES..STASH_HEADER_BYTES + STASH_NONCE_BYTES]
        .try_into()
        .map_err(|_| StashError::MalformedEnvelope)?;
    let sealed = &envelope[STASH_HEADER_BYTES + STASH_NONCE_BYTES..];
    aead_open(key, &nonce, aad.as_bytes(), sealed).ok_or(StashError::AuthenticationFailed)
}

/// One envelope as the relay hands it to a pull.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PulledEnvelope {
    /// The relay's id for the bundle; what an ACK names.
    pub bundle_id: String,
    /// The session the bundle is about, as the desktop wrote it on the put.
    pub session_id: String,
    /// Epoch milliseconds.
    pub created_at: i64,
    /// The envelope's size, defaulting to the decoded envelope length.
    pub bytes: i64,
    /// The envelope itself.
    pub envelope: Vec<u8>,
}

/// Decode a relay pull response into envelopes.
///
/// The top-level object must carry a `bundles` array. Each entry must name a
/// `bundleId` string; optional `sessionId`, `createdAt`, `bytes`, and base64
/// `envelope` fields must have the right types when present. Entries with no
/// envelope are skipped after decoding, matching Swift's `compactMap`. Missing
/// optional fields default to `""`, `0`, and the envelope length.
pub fn parse_pull_response(text: &str) -> Result<Vec<PulledEnvelope>, StashError> {
    let root = parse_json(text).map_err(|_| StashError::MalformedResponse)?;
    let Some(JsonValue::Array(entries)) = root.get("bundles") else {
        return Err(StashError::MalformedResponse);
    };
    let mut pulled = Vec::new();
    for entry in entries {
        let JsonValue::Object(map) = entry else {
            return Err(StashError::MalformedResponse);
        };
        let bundle_id = match map.get("bundleId") {
            Some(JsonValue::String(value)) => value.clone(),
            _ => return Err(StashError::MalformedResponse),
        };
        let session_id = optional_string(map, "sessionId")?;
        let created_at = optional_i64(map, "createdAt")?.unwrap_or(0);
        let bytes = optional_i64(map, "bytes")?;
        let envelope = optional_base64(map, "envelope")?;
        let Some(envelope) = envelope else {
            continue;
        };
        let bytes = bytes.unwrap_or_else(|| i64::try_from(envelope.len()).unwrap_or(i64::MAX));
        pulled.push(PulledEnvelope {
            bundle_id,
            session_id,
            created_at,
            bytes,
            envelope,
        });
    }
    Ok(pulled)
}

fn optional_string(map: &BTreeMap<String, JsonValue>, key: &str) -> Result<String, StashError> {
    match map.get(key) {
        None | Some(JsonValue::Null) => Ok(String::new()),
        Some(JsonValue::String(value)) => Ok(value.clone()),
        Some(_) => Err(StashError::MalformedResponse),
    }
}

fn optional_i64(map: &BTreeMap<String, JsonValue>, key: &str) -> Result<Option<i64>, StashError> {
    match map.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::Integer(value)) => Ok(Some(*value)),
        Some(_) => Err(StashError::MalformedResponse),
    }
}

fn optional_base64(
    map: &BTreeMap<String, JsonValue>,
    key: &str,
) -> Result<Option<Vec<u8>>, StashError> {
    match map.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(value)) => base64_decode(value)
            .map(Some)
            .ok_or(StashError::MalformedResponse),
        Some(_) => Err(StashError::MalformedResponse),
    }
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let mut values = [0u8; 4];
        let mut padding = 0usize;
        for (index, &byte) in chunk.iter().enumerate() {
            if byte == b'=' {
                if index < 2 {
                    return None;
                }
                if chunk[index..].iter().any(|&rest| rest != b'=') {
                    return None;
                }
                padding += 1;
                continue;
            }
            if padding > 0 {
                return None;
            }
            values[index] = base64_value(byte)?;
        }
        match padding {
            0 => {
                let bits = (u32::from(values[0]) << 18)
                    | (u32::from(values[1]) << 12)
                    | (u32::from(values[2]) << 6)
                    | u32::from(values[3]);
                out.push((bits >> 16) as u8);
                out.push((bits >> 8) as u8);
                out.push(bits as u8);
            }
            1 => {
                let bits = (u32::from(values[0]) << 18)
                    | (u32::from(values[1]) << 12)
                    | (u32::from(values[2]) << 6);
                out.push((bits >> 16) as u8);
                out.push((bits >> 8) as u8);
            }
            2 => {
                let bits = (u32::from(values[0]) << 18) | (u32::from(values[1]) << 12);
                out.push((bits >> 16) as u8);
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The ACK body the relay accepts.
///
/// Keys are sorted and slashes escaped to match Foundation's `JSONEncoder`.
pub fn ack_body_json(bundle_ids: &[String]) -> String {
    let mut body = BTreeMap::new();
    body.insert(
        "bundleIds".to_string(),
        JsonValue::Array(bundle_ids.iter().cloned().map(JsonValue::String).collect()),
    );
    JsonValue::Object(body).to_json().replace('/', r"\/")
}

#[cfg(test)]
mod tests {
    use super::{
        ack_body_json, envelope_aad, open_envelope, parse_pull_response, room_from_relay_base_url,
        seal_envelope, sha256_hex, StashCredentials, StashError,
    };

    const TOKEN: &str = "mz_fixture000000000000000000000000000000000000000000";
    const ROOM: &str = "X43A3N64Q9FE";
    const TOKEN_HASH: &str = "4b6efada2012a147a2454daecb4eb5565a321c8a1153a10454cab0f1610b0c3c";
    const KEY_HEX: &str = "744cb52a606c0574c9dc061dcb76bfb96f3bf9ba3466dd61844b7b9fc2261196";
    const CRED: &str = "4520e9d2a73ec3f138041304e7e42681fcfc11d2fd8250321dc9d4aa614ec697";
    const NONCE_ONE: &str = "000102030405060708090a0b";
    const AAD_ONE: &str = "v1|X43A3N64Q9FE|host-fixture-0001|dev-fixture-0001|9b8c2f65d49489ce09081f7eb34f7bc9|1795088046248";
    const PLAINTEXT_ONE: &str = r#"{"v":1,"bundleId":"b1b0c0de00000000000000000000000f","room":"X43A3N64Q9FE","hostId":"host-fixture-0001","deviceId":"dev-fixture-0001","epoch":7,"createdAt":1795088046248,"turns":[{"sessionId":"dsh:session-76fadc3d-4383-4ede-8bbf-39b0fcdea9fd","turn":12,"startedAt":1795087000000,"endedAt":1795088000000,"state":11,"interval":58,"textSeq":2710,"truncated":false,"entries":[{"interval":55,"state":5,"text":"我先看一下…","final":false},{"interval":56,"state":2,"text":"","final":false},{"interval":58,"state":6,"text":"改好了。","final":true}]}]}"#;
    const ENVELOPE_ONE: &str = "AQAAAQIDBAUGBwgJCgsvNpefL8OhyWfDCuu8dRhAscfZ99gSTrxr+IaeYuGu8WCjc7RBxr6j6rNMoWztElNBEoBp3EXg5K8RVdIxSrTv+p/Q83Pu37Io5gHgW3YuTW3Wg9aU0PXWIREUUHARJhhWzjiUVN8MAwWnmg2lOa0KYXGvsSSZmcQhIErZwkuXQx/6Q2hN0nLR6vUr5QYtEydmuqa1hGLR/VB5o3Ctzd/a+Cr40p2AR64aENbLy7N8ukS+0nH9+VNCj3HhX+UzvjuFHINQmNk3774r2g8Xnjx/bwY2Uj5jjvpvJ6E3daiXoH5l7Uc4XHEENdpH5JvIpw2VSJ7pkSJ+hdowMY8J2L1IhKz6g4aO29j1z9IVEDM8WFbkUD/Yh2NF1zT3aYwVHdnU388W218bzqere5aSCYGN3XAzVatzpcfl7mV9L4o6kLcBz2dsXJy0ss5DYuc/uAU/jkKMth/r5qvMleMV/9WvBBvFbzkerwBS4lDRRgqjUkR5+DOcS0FFXAfz/e6QLDpAN42MmPhTC6Wm4Qk/JnlQp7UO3qT/wi+l+JqHD4NyLRGd1covLhwKewVbbVDZlJhAjkGdyoL2ZY9bMo3GIwsjNZboj56G2kBfjGSssLgA3+iLTxPSAK5gfFZo0AmDOU7f+cdSuYiso6enF/bqOfXCqwc7I9jzUBSBbQPGo41qbQABsC64s1TBIFrXpJwRu/1kTh44RnRd0hWhbLrAZ2YKNGwVHIZhvvbeajv/O+7MSWMZop8+Gahrko0=";
    const NONCE_TWO: &str = "0f0e0d0c0b0a090807060504";
    const AAD_TWO: &str = "v1|X43A3N64Q9FE|host-fixture-0001|dev-fixture-0001|6e4a95aba86b1e88682c6e0866461d0b|1795088046249";
    const PLAINTEXT_TWO: &str = r#"{"v":1,"bundleId":"b1b0c0de00000000000000000000000e","room":"X43A3N64Q9FE","hostId":"host-fixture-0001","deviceId":"dev-fixture-0001","epoch":8,"createdAt":1795088046249,"turns":[]}"#;
    const ENVELOPE_TWO: &str = "AQAPDg0MCwoJCAcGBQTHKQTHZttPvJltaWa8OkZcIhml5XI5lhodDWU2fvSsMfz63ELdcQGiwcGEJJDM2z3MeFhL9ztCFyKnzwNDp2NEE2Sb0BI+g9UX0IStxtp6SkzSL9V8ZOS66VoZFjr6jPHyM51ZXy715kU+f9ttIrAY2AGKc1ZyyLJYIZMVdB1sCBF0i9hxKXx0QPEAf747MxCx2Okqf5itygyf/lW3bR9UTLfHfrG+bpB752gaxIOYkqShtR8RjVm/iFCEyDeJdlI+525wig==";

    fn from_hex(text: &str) -> Vec<u8> {
        let bytes = text.as_bytes();
        assert_eq!(bytes.len() % 2, 0);
        let mut out = Vec::with_capacity(bytes.len() / 2);
        for pair in bytes.chunks(2) {
            let high = super::hex_digit(pair[0]).unwrap();
            let low = super::hex_digit(pair[1]).unwrap();
            out.push((high << 4) | low);
        }
        out
    }

    fn to_hex(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    }

    fn base64_encode(bytes: &[u8]) -> String {
        const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
        let mut index = 0;
        while index < bytes.len() {
            let remaining = bytes.len() - index;
            let a = u32::from(bytes[index]);
            let b = if remaining > 1 {
                u32::from(bytes[index + 1])
            } else {
                0
            };
            let c = if remaining > 2 {
                u32::from(bytes[index + 2])
            } else {
                0
            };
            let bits = (a << 16) | (b << 8) | c;
            out.push(TABLE[((bits >> 18) & 63) as usize] as char);
            out.push(TABLE[((bits >> 12) & 63) as usize] as char);
            if remaining > 1 {
                out.push(TABLE[((bits >> 6) & 63) as usize] as char);
            } else {
                out.push('=');
            }
            if remaining > 2 {
                out.push(TABLE[(bits & 63) as usize] as char);
            } else {
                out.push('=');
            }
            index += 3;
        }
        out
    }

    fn fixture_credentials() -> StashCredentials {
        StashCredentials::derive(TOKEN, ROOM).unwrap()
    }

    #[test]
    fn derivation_matches_cross_language_vector() {
        let credentials = fixture_credentials();
        assert_eq!(credentials.room, ROOM);
        assert_eq!(credentials.token_hash, TOKEN_HASH);
        assert_eq!(to_hex(&credentials.key), KEY_HEX);
        assert_eq!(credentials.cred, CRED);
        assert_eq!(sha256_hex(TOKEN), TOKEN_HASH);
        assert!(StashCredentials::derive("", ROOM).is_none());
        assert!(StashCredentials::derive(TOKEN, "").is_none());
    }

    #[test]
    fn credentials_derive_from_relay_base_and_reject_no_room() {
        let base = format!("https://relay.example.com/r/{ROOM}");
        assert_eq!(
            StashCredentials::from_relay_base_url(&base, TOKEN),
            Some(fixture_credentials())
        );
        assert!(
            StashCredentials::from_relay_base_url("https://relay.example.com", TOKEN).is_none()
        );
        assert!(
            StashCredentials::from_relay_base_url(&base, "").is_none(),
            "empty token yields no credentials"
        );
    }

    #[test]
    fn room_is_last_path_component_of_relay_base() {
        assert_eq!(
            room_from_relay_base_url("https://relay.example.com/r/X43A3N64Q9FE").as_deref(),
            Some("X43A3N64Q9FE")
        );
        assert_eq!(
            room_from_relay_base_url("https://relay.example.com/r/X43A3N64Q9FE/").as_deref(),
            Some("X43A3N64Q9FE")
        );
        assert_eq!(
            room_from_relay_base_url("https://relay.example.com").as_deref(),
            None
        );
        assert_eq!(
            room_from_relay_base_url("https://relay.example.com/r/ROOM?token=1#frag/x").as_deref(),
            Some("ROOM")
        );
        assert_eq!(
            room_from_relay_base_url("https://relay.example.com/r/a%20b").as_deref(),
            Some("a b")
        );
        assert_eq!(room_from_relay_base_url("").as_deref(), None);
    }

    #[test]
    fn aad_matches_fixture_and_format() {
        assert_eq!(
            envelope_aad(
                ROOM,
                "host-fixture-0001",
                "dev-fixture-0001",
                "9b8c2f65d49489ce09081f7eb34f7bc9",
                1_795_088_046_248,
            ),
            AAD_ONE
        );
    }

    #[test]
    fn sealing_fixture_plaintext_reproduces_envelope_bytes() {
        let credentials = fixture_credentials();
        for (plaintext, nonce, aad, expected) in [
            (PLAINTEXT_ONE, NONCE_ONE, AAD_ONE, ENVELOPE_ONE),
            (PLAINTEXT_TWO, NONCE_TWO, AAD_TWO, ENVELOPE_TWO),
        ] {
            let sealed = seal_envelope(
                plaintext.as_bytes(),
                &credentials.key,
                &from_hex(nonce),
                aad,
            )
            .unwrap();
            assert_eq!(base64_encode(&sealed), expected);
        }
    }

    #[test]
    fn opening_fixture_envelope_returns_plaintext() {
        let credentials = fixture_credentials();
        for (plaintext, aad, envelope) in [
            (PLAINTEXT_ONE, AAD_ONE, ENVELOPE_ONE),
            (PLAINTEXT_TWO, AAD_TWO, ENVELOPE_TWO),
        ] {
            let raw = super::base64_decode(envelope).unwrap();
            let opened = open_envelope(&raw, &credentials.key, aad).unwrap();
            assert_eq!(String::from_utf8(opened).unwrap(), plaintext);
        }
    }

    #[test]
    fn header_layout_reserved_byte_and_wrong_context() {
        let credentials = fixture_credentials();
        let raw = super::base64_decode(ENVELOPE_ONE).unwrap();
        assert_eq!(&raw[..2], &[1, 0]);
        assert_eq!(&raw[2..14], &from_hex(NONCE_ONE)[..]);
        assert_eq!(raw.len(), 2 + 12 + PLAINTEXT_ONE.len() + 16);

        // The reserved byte is not read on open.
        let mut future_reserved = raw.clone();
        future_reserved[1] = 0xff;
        assert_eq!(
            open_envelope(&future_reserved, &credentials.key, AAD_ONE).unwrap(),
            PLAINTEXT_ONE.as_bytes()
        );

        let wrong_aad = format!("{AAD_ONE}|x");
        assert_eq!(
            open_envelope(&raw, &credentials.key, &wrong_aad),
            Err(StashError::AuthenticationFailed)
        );
        let other_key = [0x5au8; 32];
        assert_eq!(
            open_envelope(&raw, &other_key, AAD_ONE),
            Err(StashError::AuthenticationFailed)
        );

        let mut unknown = raw.clone();
        unknown[0] = 2;
        assert_eq!(
            open_envelope(&unknown, &other_key, "irrelevant"),
            Err(StashError::UnsupportedVersion)
        );

        assert_eq!(
            open_envelope(&raw[..29], &credentials.key, AAD_ONE),
            Err(StashError::MalformedEnvelope)
        );
        assert_eq!(
            seal_envelope(b"x", &credentials.key, &[0u8; 11], AAD_ONE),
            Err(StashError::MalformedEnvelope)
        );
    }

    #[test]
    fn pull_response_decodes_and_skips_entries_without_envelope() {
        let body = format!(
            r#"{{"bundles":[{{"bundleId":"9b8c2f65d49489ce09081f7eb34f7bc9","sessionId":"s1","createdAt":1795088046248,"bytes":12,"envelope":"{ENVELOPE_ONE}"}},{{"bundleId":"no-envelope","sessionId":"s2","createdAt":5}},{{"bundleId":"defaults","envelope":"{ENVELOPE_TWO}"}}]}}"#
        );
        let pulled = parse_pull_response(&body).unwrap();
        assert_eq!(pulled.len(), 2);
        assert_eq!(pulled[0].bundle_id, "9b8c2f65d49489ce09081f7eb34f7bc9");
        assert_eq!(pulled[0].session_id, "s1");
        assert_eq!(pulled[0].created_at, 1_795_088_046_248);
        assert_eq!(pulled[0].bytes, 12);
        assert_eq!(base64_encode(&pulled[0].envelope), ENVELOPE_ONE);
        assert_eq!(pulled[1].bundle_id, "defaults");
        assert_eq!(pulled[1].session_id, "");
        assert_eq!(pulled[1].created_at, 0);
        assert_eq!(pulled[1].bytes, pulled[1].envelope.len() as i64);
        assert_eq!(base64_encode(&pulled[1].envelope), ENVELOPE_TWO);
    }

    #[test]
    fn pull_response_rejects_malformed_contract() {
        for body in [
            "not json",
            "{}",
            r#"{"bundles":{}}"#,
            r#"{"bundles":[{}]}"#,
            r#"{"bundles":[{"bundleId":1}]}"#,
            r#"{"bundles":[{"bundleId":"b","sessionId":4}]}"#,
            r#"{"bundles":[{"bundleId":"b","createdAt":"x"}]}"#,
            r#"{"bundles":[{"bundleId":"b","bytes":[]}]}"#,
            r#"{"bundles":[{"bundleId":"b","envelope":"***"}]}"#,
            r#"{"bundles":["not-an-object"]}"#,
        ] {
            assert_eq!(
                parse_pull_response(body),
                Err(StashError::MalformedResponse),
                "{body}"
            );
        }
        assert_eq!(
            parse_pull_response(r#"{"bundles":[]}"#).unwrap(),
            Vec::new()
        );
        // An entry with no envelope still validates the other present fields.
        assert_eq!(
            parse_pull_response(r#"{"bundles":[{"bundleId":"b","sessionId":1}]}"#),
            Err(StashError::MalformedResponse)
        );
        assert_eq!(
            parse_pull_response(r#"{"bundles":[{"bundleId":"b","envelope":null}]}"#)
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn debug_redacts_stash_secret_material() {
        let credentials = fixture_credentials();
        let rendered = format!("{credentials:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains(TOKEN_HASH));
        assert!(!rendered.contains(KEY_HEX));
        assert!(!rendered.contains(CRED));
        assert!(rendered.contains(ROOM));
    }

    #[test]
    fn ack_body_is_compact_and_escapes_like_json_encoder() {
        assert_eq!(
            ack_body_json(&["bundle-1".to_string(), "bundle/2".to_string()]),
            r#"{"bundleIds":["bundle-1","bundle\/2"]}"#
        );
        assert_eq!(ack_body_json(&[]), r#"{"bundleIds":[]}"#);
    }
}
