//! The MizarNet crypto fixture is the contract with CryptoKit.
//!
//! Signatures in the fixture are one valid sample. They verify. They are not
//! reproduced byte for byte.

use mizar_protocol::{
    open_data, parse_json, session_keys, session_salt, x25519, x25519_public, Identity, JsonValue,
    Purpose,
};

fn fixture() -> JsonValue {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/p2p-wire.json");
    let text = std::fs::read_to_string(path).expect("vendored p2p-wire.json");
    parse_json(&text).expect("p2p fixture JSON")
}

fn hex_bytes(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex"))
        .collect()
}

fn hex32(text: &str) -> [u8; 32] {
    hex_bytes(text).try_into().expect("32 bytes")
}

fn field<'a>(value: &'a JsonValue, key: &str) -> &'a str {
    value
        .get(key)
        .and_then(JsonValue::as_str)
        .unwrap_or_else(|| panic!("missing {key}"))
}

#[test]
fn sibling_fixtures_match_when_the_workspace_is_checked_out() {
    let vendored = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/p2p-wire.json"
    ))
    .unwrap();
    for sibling in [
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../iOS/protocol/fixtures/p2p/wire.json"
        ),
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../AGI Mizar/protocol/fixtures/p2p/wire.json"
        ),
    ] {
        let Ok(bytes) = std::fs::read(sibling) else {
            continue;
        };
        assert_eq!(
            bytes, vendored,
            "{sibling} drifted from the vendored fixture"
        );
    }
}

#[test]
fn identity_endpoint_and_signature_match_the_fixture() {
    let root = fixture();
    let identity = root.get("identity").expect("identity");
    let secret = hex_bytes(field(identity, "secretHex"));
    let derived = Identity::derived(&secret, Purpose::Host);
    assert_eq!(derived.endpoint_id, field(identity, "endpointId"));
    assert_eq!(derived.short_id, field(identity, "shortId"));
    let message = hex_bytes(field(identity, "messageHex"));
    let signature = hex_bytes(field(identity, "signatureHex"));
    assert!(Identity::verify(&derived.endpoint_id, &message, &signature));
    assert!(Identity::verify(
        &derived.endpoint_id,
        &message,
        &derived.sign(&message)
    ));
    assert!(!Identity::verify(
        &derived.endpoint_id,
        b"other",
        &signature
    ));
    assert!(!Identity::verify("not-an-id", &message, &signature));

    let device = Identity::derived(&[0x22; 32], Purpose::Device);
    let hello = root.get("clientHello").expect("clientHello");
    assert_eq!(device.endpoint_id, field(hello, "endpointId"));
    let handshake = hex_bytes(field(hello, "handshakeMessageHex"));
    let hello_signature = hex_bytes(field(hello, "signatureHex"));
    assert!(Identity::verify(
        &device.endpoint_id,
        &handshake,
        &hello_signature
    ));
}

#[test]
fn session_salt_and_keys_match_the_fixture() {
    let root = fixture();
    let session = root.get("session").expect("session");
    let local = field(session, "localEndpointId");
    let remote = field(session, "remoteEndpointId");
    assert_eq!(
        hex32(field(session, "saltHex")),
        session_salt(local, remote)
    );
    assert_eq!(session_salt(local, remote), session_salt(remote, local));
    let shared = hex32(field(session, "sharedSecretHex"));
    let salt = hex32(field(session, "saltHex"));
    let keys = session_keys(&shared, &salt, true);
    assert_eq!(hex32(field(session, "dialerToAcceptorKeyHex")), keys.seal);
    assert_eq!(hex32(field(session, "acceptorToDialerKeyHex")), keys.open);
    let swapped = session_keys(&shared, &salt, false);
    assert_eq!(swapped.seal, keys.open);
    assert_eq!(swapped.open, keys.seal);
}

#[test]
fn agreement_and_sealed_packet_match_the_fixture() {
    let root = fixture();
    let agreement = root.get("agreement").expect("agreement");
    let local = hex32(field(agreement, "localSecretHex"));
    let remote_public = hex32(field(agreement, "remotePublicKeyHex"));
    assert_eq!(
        x25519_public(&local),
        hex32(field(agreement, "localPublicKeyHex"))
    );
    let shared = x25519(&local, &remote_public);
    assert_eq!(shared, hex32(field(agreement, "sharedSecretHex")));

    let data = root.get("data").expect("data");
    let session = root.get("session").expect("session");
    let key = hex32(field(session, "dialerToAcceptorKeyHex"));
    let aad = hex_bytes(field(data, "authenticatedDataHex"));
    let sealed = hex_bytes(field(data, "sealedHex"));
    let opened = open_data(&key, 7, &aad, &sealed).expect("fixture packet opens");
    assert_eq!(opened, hex_bytes(field(data, "plaintextHex")));
    let mut bad = sealed.clone();
    bad[0] ^= 1;
    assert!(open_data(&key, 7, &aad, &bad).is_none());
}
