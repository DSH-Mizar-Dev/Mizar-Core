//! UniFFI bridge for offline stash credentials, envelopes, and relay JSON.
//!
//! The HTTP transport stays in the phone shell. This module only exposes the
//! pure wire pieces: derivation, AAD construction, ChaCha20-Poly1305 framing,
//! pull response decoding, and the ACK body.

use mizar_protocol::{
    ack_body_json as protocol_ack_body_json, envelope_aad, open_envelope, parse_pull_response,
    room_from_relay_base_url, seal_envelope, sha256_hex, StashCredentials, StashError,
};

use crate::FfiError;

/// Credentials and room derived from one pairing.
#[derive(uniffi::Record, Clone, Eq, PartialEq)]
pub struct StashCredentialsInfo {
    /// The relay room, taken from the pairing's relay base URL.
    pub room: String,
    /// `SHA-256(token)`, lowercase hex.
    pub token_hash: String,
    /// The 32-byte content key.
    pub key: Vec<u8>,
    /// The pull credential the relay compares.
    pub cred: String,
}

impl std::fmt::Debug for StashCredentialsInfo {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StashCredentialsInfo")
            .field("room", &self.room)
            .field("token_hash", &"<redacted>")
            .field("key", &"<redacted>")
            .field("cred", &"<redacted>")
            .finish()
    }
}

/// One envelope as the relay hands it to a pull.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct StashPulledEnvelopeInfo {
    /// The relay's id for the bundle; what an ACK names.
    pub bundle_id: String,
    /// The session the bundle is about.
    pub session_id: String,
    /// Epoch milliseconds.
    pub created_at: i64,
    /// The envelope's size, defaulting to the decoded envelope length.
    pub bytes: i64,
    /// The envelope itself.
    pub envelope: Vec<u8>,
}

fn credentials_info(credentials: StashCredentials) -> StashCredentialsInfo {
    StashCredentialsInfo {
        room: credentials.room.clone(),
        token_hash: credentials.token_hash.clone(),
        key: credentials.key.to_vec(),
        cred: credentials.cred.clone(),
    }
}

fn map_error(error: StashError) -> FfiError {
    match error {
        StashError::MalformedEnvelope => FfiError::StashMalformedEnvelope,
        StashError::UnsupportedVersion => FfiError::StashUnsupportedVersion,
        StashError::AuthenticationFailed => FfiError::StashAuthenticationFailed,
        StashError::MalformedResponse => FfiError::BadPayload,
    }
}

fn key32(key: &[u8]) -> Result<[u8; 32], FfiError> {
    key.try_into().map_err(|_| FfiError::BadPayload)
}

pub(crate) fn credentials(device_token: &str, room: &str) -> Option<StashCredentialsInfo> {
    StashCredentials::derive(device_token, room).map(credentials_info)
}

pub(crate) fn credentials_from_relay_base_url(
    relay_base_url: &str,
    device_token: &str,
) -> Option<StashCredentialsInfo> {
    StashCredentials::from_relay_base_url(relay_base_url, device_token).map(credentials_info)
}

pub(crate) fn room_from_url(relay_base_url: &str) -> Option<String> {
    room_from_relay_base_url(relay_base_url)
}

pub(crate) fn aad(
    room: &str,
    host_id: &str,
    device_id: &str,
    bundle_id: &str,
    created_at: i64,
) -> String {
    envelope_aad(room, host_id, device_id, bundle_id, created_at)
}

pub(crate) fn seal(
    plaintext: &[u8],
    key: &[u8],
    nonce: &[u8],
    aad: &str,
) -> Result<Vec<u8>, FfiError> {
    let key = key32(key)?;
    seal_envelope(plaintext, &key, nonce, aad).map_err(map_error)
}

pub(crate) fn open(envelope: &[u8], key: &[u8], aad: &str) -> Result<Vec<u8>, FfiError> {
    let key = key32(key)?;
    open_envelope(envelope, &key, aad).map_err(map_error)
}

pub(crate) fn parse_pull(json: &str) -> Result<Vec<StashPulledEnvelopeInfo>, FfiError> {
    let pulled = parse_pull_response(json).map_err(map_error)?;
    Ok(pulled
        .into_iter()
        .map(|entry| StashPulledEnvelopeInfo {
            bundle_id: entry.bundle_id,
            session_id: entry.session_id,
            created_at: entry.created_at,
            bytes: entry.bytes,
            envelope: entry.envelope,
        })
        .collect())
}

pub(crate) fn ack_body(bundle_ids: &[String]) -> String {
    protocol_ack_body_json(bundle_ids)
}

pub(crate) fn hash_hex(text: &str) -> String {
    sha256_hex(text)
}

#[cfg(test)]
mod tests {
    use super::{
        aad, ack_body, credentials, credentials_from_relay_base_url, hash_hex, open, parse_pull,
        room_from_url, seal,
    };
    use crate::{CoreHandle, FfiError};

    const TOKEN: &str = "mz_fixture000000000000000000000000000000000000000000";
    const ROOM: &str = "X43A3N64Q9FE";
    const TOKEN_HASH: &str = "4b6efada2012a147a2454daecb4eb5565a321c8a1153a10454cab0f1610b0c3c";
    const KEY_HEX: &str = "744cb52a606c0574c9dc061dcb76bfb96f3bf9ba3466dd61844b7b9fc2261196";
    const CRED: &str = "4520e9d2a73ec3f138041304e7e42681fcfc11d2fd8250321dc9d4aa614ec697";
    const AAD_ONE: &str = "v1|X43A3N64Q9FE|host-fixture-0001|dev-fixture-0001|9b8c2f65d49489ce09081f7eb34f7bc9|1795088046248";
    const PLAINTEXT_ONE: &str = r#"{"v":1,"bundleId":"b1b0c0de00000000000000000000000f","room":"X43A3N64Q9FE","hostId":"host-fixture-0001","deviceId":"dev-fixture-0001","epoch":7,"createdAt":1795088046248,"turns":[{"sessionId":"dsh:session-76fadc3d-4383-4ede-8bbf-39b0fcdea9fd","turn":12,"startedAt":1795087000000,"endedAt":1795088000000,"state":11,"interval":58,"textSeq":2710,"truncated":false,"entries":[{"interval":55,"state":5,"text":"我先看一下…","final":false},{"interval":56,"state":2,"text":"","final":false},{"interval":58,"state":6,"text":"改好了。","final":true}]}]}"#;
    const ENVELOPE_ONE: &str = "AQAAAQIDBAUGBwgJCgsvNpefL8OhyWfDCuu8dRhAscfZ99gSTrxr+IaeYuGu8WCjc7RBxr6j6rNMoWztElNBEoBp3EXg5K8RVdIxSrTv+p/Q83Pu37Io5gHgW3YuTW3Wg9aU0PXWIREUUHARJhhWzjiUVN8MAwWnmg2lOa0KYXGvsSSZmcQhIErZwkuXQx/6Q2hN0nLR6vUr5QYtEydmuqa1hGLR/VB5o3Ctzd/a+Cr40p2AR64aENbLy7N8ukS+0nH9+VNCj3HhX+UzvjuFHINQmNk3774r2g8Xnjx/bwY2Uj5jjvpvJ6E3daiXoH5l7Uc4XHEENdpH5JvIpw2VSJ7pkSJ+hdowMY8J2L1IhKz6g4aO29j1z9IVEDM8WFbkUD/Yh2NF1zT3aYwVHdnU388W218bzqere5aSCYGN3XAzVatzpcfl7mV9L4o6kLcBz2dsXJy0ss5DYuc/uAU/jkKMth/r5qvMleMV/9WvBBvFbzkerwBS4lDRRgqjUkR5+DOcS0FFXAfz/e6QLDpAN42MmPhTC6Wm4Qk/JnlQp7UO3qT/wi+l+JqHD4NyLRGd1covLhwKewVbbVDZlJhAjkGdyoL2ZY9bMo3GIwsjNZboj56G2kBfjGSssLgA3+iLTxPSAK5gfFZo0AmDOU7f+cdSuYiso6enF/bqOfXCqwc7I9jzUBSBbQPGo41qbQABsC64s1TBIFrXpJwRu/1kTh44RnRd0hWhbLrAZ2YKNGwVHIZhvvbeajv/O+7MSWMZop8+Gahrko0=";

    fn from_hex(text: &str) -> Vec<u8> {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len() / 2);
        for pair in bytes.chunks(2) {
            let high = (pair[0] as char).to_digit(16).unwrap() as u8;
            let low = (pair[1] as char).to_digit(16).unwrap() as u8;
            out.push((high << 4) | low);
        }
        out
    }

    fn base64_decode(text: &str) -> Vec<u8> {
        const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let mut buffer = 0u32;
        let mut bits = 0u32;
        for byte in text.bytes() {
            if byte == b'=' {
                break;
            }
            let value = TABLE.iter().position(|&c| c == byte).unwrap() as u32;
            buffer = (buffer << 6) | value;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((buffer >> bits) as u8);
            }
        }
        out
    }

    #[test]
    fn credentials_and_room_bridge() {
        let info = credentials(TOKEN, ROOM).unwrap();
        assert_eq!(info.room, ROOM);
        assert_eq!(info.token_hash, TOKEN_HASH);
        assert_eq!(
            info.key
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            KEY_HEX
        );
        assert_eq!(info.cred, CRED);
        assert_eq!(hash_hex(TOKEN), TOKEN_HASH);
        assert!(credentials("", ROOM).is_none());
        assert_eq!(
            credentials_from_relay_base_url(&format!("https://relay.example.com/r/{ROOM}"), TOKEN),
            Some(info)
        );
        assert_eq!(
            room_from_url("https://relay.example.com/r/X43A3N64Q9FE/").as_deref(),
            Some("X43A3N64Q9FE")
        );
        assert_eq!(room_from_url("https://relay.example.com"), None);
    }

    #[test]
    fn envelope_bridge_errors_keep_distinct_semantics() {
        let info = credentials(TOKEN, ROOM).unwrap();
        let aad = aad(
            ROOM,
            "host-fixture-0001",
            "dev-fixture-0001",
            "9b8c2f65d49489ce09081f7eb34f7bc9",
            1_795_088_046_248,
        );
        assert_eq!(aad, AAD_ONE);
        let nonce = from_hex("000102030405060708090a0b");
        let sealed = seal(PLAINTEXT_ONE.as_bytes(), &info.key, &nonce, &aad).unwrap();
        assert_eq!(sealed, base64_decode(ENVELOPE_ONE));
        let opened = open(&sealed, &info.key, &aad).unwrap();
        assert_eq!(opened, PLAINTEXT_ONE.as_bytes());

        assert_eq!(
            open(&sealed, &info.key, &format!("{aad}|x")),
            Err(FfiError::StashAuthenticationFailed)
        );
        let mut unknown = sealed.clone();
        unknown[0] = 2;
        assert_eq!(
            open(&unknown, &[0u8; 32], "irrelevant"),
            Err(FfiError::StashUnsupportedVersion)
        );
        assert_eq!(
            open(&[1, 0, 0], &info.key, &aad),
            Err(FfiError::StashMalformedEnvelope)
        );
        assert_eq!(
            seal(b"x", &info.key, &[0u8; 11], &aad),
            Err(FfiError::StashMalformedEnvelope)
        );
        assert_eq!(
            seal(b"x", &[0u8; 31], &nonce, &aad),
            Err(FfiError::BadPayload)
        );
    }

    #[test]
    fn pull_and_ack_bridge() {
        let body = format!(
            r#"{{"bundles":[{{"bundleId":"b1","sessionId":"s1","createdAt":1795088046248,"bytes":12,"envelope":"{ENVELOPE_ONE}"}},{{"bundleId":"b2"}}]}}"#
        );
        let pulled = parse_pull(&body).unwrap();
        assert_eq!(pulled.len(), 1);
        assert_eq!(pulled[0].bundle_id, "b1");
        assert_eq!(pulled[0].session_id, "s1");
        assert_eq!(pulled[0].created_at, 1_795_088_046_248);
        assert_eq!(pulled[0].bytes, 12);
        assert_eq!(pulled[0].envelope, base64_decode(ENVELOPE_ONE));
        assert_eq!(parse_pull("not json"), Err(FfiError::BadPayload));
        assert_eq!(
            ack_body(&["a".to_string(), "b".to_string()]),
            r#"{"bundleIds":["a","b"]}"#
        );
    }

    #[test]
    fn core_handle_exposes_stash_methods() {
        let core = CoreHandle::new();
        let info = core
            .stash_credentials(TOKEN.to_string(), ROOM.to_string())
            .unwrap();
        assert_eq!(info.token_hash, TOKEN_HASH);
        assert_eq!(
            core.stash_credentials_from_relay_base_url(
                format!("https://relay.example.com/r/{ROOM}"),
                TOKEN.to_string(),
            ),
            Some(info.clone())
        );
        assert_eq!(
            core.stash_room_from_relay_base_url(
                "https://relay.example.com/r/X43A3N64Q9FE/".to_string()
            )
            .as_deref(),
            Some(ROOM)
        );
        assert_eq!(
            core.stash_envelope_aad(
                ROOM.to_string(),
                "host-fixture-0001".to_string(),
                "dev-fixture-0001".to_string(),
                "9b8c2f65d49489ce09081f7eb34f7bc9".to_string(),
                1_795_088_046_248,
            ),
            AAD_ONE
        );
        let nonce = from_hex("000102030405060708090a0b");
        let sealed = core
            .stash_envelope_seal(
                PLAINTEXT_ONE.as_bytes().to_vec(),
                info.key.clone(),
                nonce,
                AAD_ONE.to_string(),
            )
            .unwrap();
        assert_eq!(
            core.stash_envelope_open(sealed.clone(), info.key, AAD_ONE.to_string())
                .unwrap(),
            PLAINTEXT_ONE.as_bytes()
        );
        let pulled = core
            .stash_parse_pull_response(format!(
                r#"{{"bundles":[{{"bundleId":"b1","envelope":"{ENVELOPE_ONE}"}}]}}"#
            ))
            .unwrap();
        assert_eq!(pulled[0].bundle_id, "b1");
        assert_eq!(
            core.stash_ack_body_json(vec!["b1".to_string()]),
            r#"{"bundleIds":["b1"]}"#
        );
        assert_eq!(core.stash_sha256_hex(TOKEN.to_string()), TOKEN_HASH);
    }
}
