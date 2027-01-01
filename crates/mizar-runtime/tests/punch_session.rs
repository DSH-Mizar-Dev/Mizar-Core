//! A punched session against another punched session, with the clock injected.

use mizar_protocol::{parse_close, parse_header, parse_json, x25519_public, PacketType, Purpose};
use mizar_runtime::{
    signed_hello, verified_hello, PunchHealth, PunchOpen, PunchRole, PunchSession, SessionKeyError,
};

fn secret(fill: u8) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = fill.wrapping_add(index as u8);
    }
    out
}

fn open_pair(chunk_bytes: usize) -> (PunchSession, PunchSession) {
    let dialer_secret = secret(0x40);
    let acceptor_secret = secret(0x90);
    let dialer_id = "dialer.example";
    let acceptor_id = "acceptor.example";
    let connection_id = 0xfedc_ba98_7654_3210;
    let dialer = PunchSession::open(PunchOpen {
        role: PunchRole::Dialer,
        connection_id,
        local_endpoint_id: dialer_id,
        remote_endpoint_id: acceptor_id,
        local_ephemeral_secret: &dialer_secret,
        remote_ephemeral_public: &x25519_public(&acceptor_secret),
        now_ms: 0,
        from_own_punch: true,
        chunk_bytes,
        keepalive_ms: 22_000,
    })
    .expect("dialer");
    let acceptor = PunchSession::open(PunchOpen {
        role: PunchRole::Acceptor,
        connection_id,
        local_endpoint_id: acceptor_id,
        remote_endpoint_id: dialer_id,
        local_ephemeral_secret: &acceptor_secret,
        remote_ephemeral_public: &x25519_public(&dialer_secret),
        now_ms: 0,
        from_own_punch: false,
        chunk_bytes,
        keepalive_ms: 22_000,
    })
    .expect("acceptor");
    (dialer, acceptor)
}

fn deliver(from: &mut PunchSession, to: &mut PunchSession, now_ms: u64) {
    for packet in from.drain_outbound() {
        to.receive_datagram(&packet, now_ms);
    }
}

#[test]
fn fixture_client_hello_verifies() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/p2p-wire.json");
    let text = std::fs::read_to_string(path).unwrap();
    let root = parse_json(&text).unwrap();
    let hello = root.get("clientHello").unwrap();
    let packet_hex = hello
        .get("packetHex")
        .and_then(|value| value.as_str())
        .unwrap();
    let mut packet = hex_bytes(packet_hex);
    let verified = verified_hello(&packet).expect("fixture hello");
    assert_eq!(verified.kind, PacketType::ClientHello);
    assert_eq!(verified.connection_id, 0xfedc_ba98_7654_3210);
    assert_eq!(
        verified.endpoint_id,
        hello
            .get("endpointId")
            .and_then(|value| value.as_str())
            .unwrap()
    );
    let last = packet.len() - 1;
    packet[last] ^= 1;
    assert!(verified_hello(&packet).is_none());
}

#[test]
fn open_refuses_an_all_zero_x25519_shared_secret() {
    let config = PunchOpen {
        role: PunchRole::Dialer,
        connection_id: 1,
        local_endpoint_id: "dialer.example",
        remote_endpoint_id: "acceptor.example",
        local_ephemeral_secret: &secret(0x40),
        remote_ephemeral_public: &[0u8; 32],
        now_ms: 0,
        from_own_punch: true,
        chunk_bytes: 1024,
        keepalive_ms: 22_000,
    };
    assert_eq!(PunchSession::open(config).err(), Some(SessionKeyError));
}

#[test]
fn messages_cross_and_acks_clear_the_window() {
    let (mut dialer, mut acceptor) = open_pair(1024);
    dialer.send(b"hello mizar", 0).unwrap();
    deliver(&mut dialer, &mut acceptor, 10);
    assert_eq!(acceptor.pop_message().unwrap(), b"hello mizar");
    assert_eq!(dialer.pending_count(), 1);
    acceptor.tick(25);
    deliver(&mut acceptor, &mut dialer, 25);
    assert_eq!(dialer.pending_count(), 0);
    assert_eq!(dialer.health(), PunchHealth::Healthy { rtt_ms: 25 });

    acceptor.send(b"back", 30).unwrap();
    deliver(&mut acceptor, &mut dialer, 40);
    assert_eq!(dialer.pop_message().unwrap(), b"back");
}

#[test]
fn a_lost_packet_is_retransmitted_and_then_delivered() {
    let (mut dialer, mut acceptor) = open_pair(1024);
    dialer.send(b"once", 0).unwrap();
    let dropped = dialer.drain_outbound();
    assert_eq!(dropped.len(), 1);
    dialer.tick(400);
    deliver(&mut dialer, &mut acceptor, 400);
    assert_eq!(acceptor.pop_message().unwrap(), b"once");
    assert!(acceptor.pop_message().is_none());
}

#[test]
fn an_early_chunk_waits_for_the_gap() {
    let (mut dialer, mut acceptor) = open_pair(1);
    dialer.send(b"ab", 0).unwrap();
    let mut packets = dialer.drain_outbound();
    assert_eq!(packets.len(), 2);
    let first = packets.remove(0);
    acceptor.receive_datagram(&packets[0], 5);
    assert!(acceptor.pop_message().is_none());
    acceptor.receive_datagram(&first, 6);
    assert_eq!(acceptor.pop_message().unwrap(), b"ab");
}

#[test]
fn a_flipped_tag_is_ignored() {
    let (mut dialer, mut acceptor) = open_pair(1024);
    dialer.send(b"safe", 0).unwrap();
    let mut packets = dialer.drain_outbound();
    let packet = &mut packets[0];
    let last = packet.len() - 1;
    packet[last] ^= 1;
    acceptor.receive_datagram(packet, 5);
    assert!(acceptor.pop_message().is_none());
    assert!(!acceptor.is_closed());
}

#[test]
fn close_is_answered_and_clears_the_queue() {
    let (mut dialer, mut acceptor) = open_pair(1024);
    dialer.send(b"late", 0).unwrap();
    deliver(&mut dialer, &mut acceptor, 5);
    dialer.close();
    deliver(&mut dialer, &mut acceptor, 6);
    assert!(acceptor.is_closed());
    assert!(acceptor.pop_message().is_none());
    let reply = acceptor.drain_outbound();
    assert_eq!(reply.len(), 1);
    let (_, reason) = parse_close(&reply[0]).unwrap();
    assert_eq!(reason, "the peer closed the session: closed locally");
    assert!(dialer.send(b"nope", 7).is_err());
}

#[test]
fn idle_trips_on_the_retransmit_tick_past_sixty_six_seconds() {
    let (mut dialer, _) = open_pair(1024);
    dialer.tick(66_000);
    assert_eq!(dialer.health(), PunchHealth::Unknown);
    dialer.tick(66_100);
    assert_eq!(
        dialer.health(),
        PunchHealth::Degraded {
            rtt_ms: 0,
            loss_percent: 100,
        }
    );
}

#[test]
fn an_empty_message_and_a_keepalive_round_trip() {
    let (mut dialer, mut acceptor) = open_pair(1024);
    dialer.send(b"", 0).unwrap();
    deliver(&mut dialer, &mut acceptor, 1);
    assert_eq!(acceptor.pop_message().unwrap(), b"");
    dialer.tick(22_000);
    let packets = dialer.drain_outbound();
    assert!(packets.iter().any(
        |packet| parse_header(packet).map(|header| header.kind) == Some(PacketType::Keepalive)
    ));
}

#[test]
fn our_own_hello_verifies_and_a_device_key_is_stable() {
    let identity = mizar_protocol::Identity::derived(&[0x22; 32], Purpose::Device);
    let public = x25519_public(&secret(0x40));
    let packet = signed_hello(&identity, PacketType::ClientHello, 7, &public);
    let verified = verified_hello(&packet).unwrap();
    assert_eq!(verified.endpoint_id, identity.endpoint_id);
    assert_eq!(verified.ephemeral_public, public);
    assert_eq!(verified.connection_id, 7);
}

fn hex_bytes(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
        .collect()
}
