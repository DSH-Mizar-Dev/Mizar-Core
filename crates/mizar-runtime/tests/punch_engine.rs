//! The punch engine against another punch engine, clock injected, no sockets.

use mizar_protocol::{parse_header, Candidate, CandidateKind, Identity, PacketType, MAGIC_COOKIE};
use mizar_runtime::{Intent, Policy, PunchEngine, PunchEngineError, PunchHealth, SocketAddr};

fn secret(fill: u8) -> [u8; 32] {
    let mut out = [fill; 32];
    out[31] = fill.wrapping_add(1);
    out
}

fn policy() -> Policy {
    Policy {
        punch_rounds: 4,
        punch_interval_ms: 100,
        stream_chunk_bytes: 512,
        keepalive_ms: 22_000,
        stun_budget_ms: 700,
        acceptor_punch_window_ms: 400,
        punch_answer_grace_ms: 150,
        candidate_grace_ms: 200,
    }
}

fn engine(fill: u8, port: u16) -> PunchEngine {
    let mut engine = PunchEngine::new(Identity::from_seed([fill; 32]), policy());
    engine
        .start(
            0,
            SocketAddr {
                host: "127.0.0.1".to_string(),
                port,
            },
            &["127.0.0.1".to_string()],
            &[],
        )
        .unwrap();
    engine
}

fn exchange(left: &mut PunchEngine, right: &mut PunchEngine, now_ms: u64) {
    for _ in 0..8 {
        let left_packets = left.drain_outbound();
        let right_packets = right.drain_outbound();
        if left_packets.is_empty() && right_packets.is_empty() {
            break;
        }
        let left_addr = left.local_address().clone();
        let right_addr = right.local_address().clone();
        for packet in left_packets {
            if packet.destination == right_addr {
                right.push_inbound(now_ms, left_addr.clone(), &packet.bytes);
            }
        }
        for packet in right_packets {
            if packet.destination == left_addr {
                left.push_inbound(now_ms, right_addr.clone(), &packet.bytes);
            }
        }
    }
}

fn commit(left: &mut PunchEngine, right: &mut PunchEngine) {
    left.poll(150);
    right.poll(150);
    exchange(left, right, 150);
}

#[test]
fn dial_before_start_is_refused() {
    let mut engine = PunchEngine::new(Identity::from_seed([1; 32]), policy());
    let error = engine
        .begin_dial(0, "peer", &["127.0.0.1:9".to_string()], 1_000)
        .unwrap_err();
    assert_eq!(error, PunchEngineError::NotStarted);
}

#[test]
fn a_second_dial_is_refused() {
    let mut phone = engine(0x22, 9001);
    phone.note_intent(Intent::Dial);
    phone
        .begin_dial(0, "peer", &["127.0.0.1:1".to_string()], 2_000)
        .unwrap();
    let error = phone
        .begin_dial(10, "peer", &["127.0.0.1:1".to_string()], 200)
        .unwrap_err();
    assert_eq!(error, PunchEngineError::DialInFlight);
}

#[test]
fn empty_candidates_fail_when_the_grace_ends() {
    let mut phone = engine(0x22, 9001);
    phone.note_intent(Intent::Dial);
    assert!(phone.begin_dial(0, "peer", &[], 5_000).unwrap().is_none());
    phone.poll(199);
    assert!(phone.take_outcome().is_none());
    phone.poll(200);
    assert_eq!(
        phone.take_outcome(),
        Some(Err(PunchEngineError::PunchFailed(
            "no candidate addresses to dial"
        )))
    );
}

#[test]
fn a_candidate_that_arrives_during_grace_is_punched() {
    let mut phone = engine(0x22, 9001);
    phone.note_intent(Intent::Dial);
    phone.begin_dial(0, "peer", &[], 5_000).unwrap();
    phone.offer_candidates(50, &[Candidate::new(CandidateKind::Host, "10.0.0.8", 9, 0)]);
    phone.poll(50);
    let outbound = phone.drain_outbound();
    assert_eq!(outbound.len(), 1);
    assert_eq!(outbound[0].destination.host, "10.0.0.8");
    assert_eq!(outbound[0].destination.port, 9);
    let header = parse_header(&outbound[0].bytes).unwrap();
    assert_eq!(header.kind, PacketType::ClientHello);
}

#[test]
fn host_hints_are_tried_before_relay_offers() {
    let mut phone = engine(0x22, 9001);
    phone.note_intent(Intent::Dial);
    phone.offer_candidates(
        0,
        &[Candidate::new(CandidateKind::Relay, "198.51.100.8", 9, 0)],
    );
    phone
        .begin_dial(0, "peer", &["10.0.0.8:9".to_string()], 1_000)
        .unwrap();
    let outbound = phone.drain_outbound();
    assert!(outbound.len() >= 2);
    assert_eq!(outbound[0].destination.host, "10.0.0.8");
    assert_eq!(outbound[1].destination.host, "198.51.100.8");
}

#[test]
fn an_unanswered_dial_stops_hellos_after_the_rounds_and_times_out_at_the_budget() {
    let mut phone = engine(0x22, 9001);
    phone.note_intent(Intent::Dial);
    phone
        .begin_dial(0, "peer", &["127.0.0.1:1".to_string()], 5_000)
        .unwrap();
    phone.poll(399);
    assert!(phone.take_outcome().is_none());
    phone.poll(400);
    let hellos = phone.drain_outbound();
    assert_eq!(hellos.len(), 4);
    assert!(phone.take_outcome().is_none());
    phone.poll(4_999);
    assert!(phone.take_outcome().is_none());
    assert!(phone.drain_outbound().is_empty());
    phone.poll(5_000);
    assert_eq!(
        phone.take_outcome(),
        Some(Err(PunchEngineError::DialTimeout))
    );
}

#[test]
fn an_unanswered_dial_waits_for_a_budget_longer_than_the_rounds() {
    let mut short = policy();
    short.punch_rounds = 6;
    short.punch_interval_ms = 60;
    let mut phone = PunchEngine::new(Identity::from_seed([0x22; 32]), short);
    phone
        .start(
            0,
            SocketAddr {
                host: "127.0.0.1".to_string(),
                port: 9001,
            },
            &["127.0.0.1".to_string()],
            &[],
        )
        .unwrap();
    phone.note_intent(Intent::Dial);
    phone
        .begin_dial(0, "peer", &["127.0.0.1:1".to_string()], 400)
        .unwrap();
    phone.poll(360);
    assert!(phone.take_outcome().is_none());
    phone.poll(399);
    assert!(phone.take_outcome().is_none());
    phone.poll(400);
    assert_eq!(
        phone.take_outcome(),
        Some(Err(PunchEngineError::DialTimeout))
    );
}

#[test]
fn a_late_answer_after_the_rounds_still_forms_the_session() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    desktop.note_intent(Intent::Accept);
    phone.note_intent(Intent::Dial);
    phone.push_connection_id(50);
    phone.push_ephemeral_secret(secret(0x40));
    desktop.push_ephemeral_secret(secret(0x91));
    let desktop_id = desktop.endpoint_id().to_string();
    phone
        .begin_dial(0, &desktop_id, &["127.0.0.1:9000".to_string()], 1_000)
        .unwrap();
    let hellos = phone.drain_outbound();
    desktop.push_inbound(0, phone.local_address().clone(), &hellos[0].bytes);
    let answers = desktop.drain_outbound();
    assert_eq!(answers.len(), 1);
    desktop.poll(150);
    assert_eq!(desktop.take_incoming(), Some(50));

    // The phone's hello rounds end at 400ms; the answer is held until 600ms.
    phone.poll(400);
    assert!(phone.take_outcome().is_none());
    phone.push_inbound(600, desktop.local_address().clone(), &answers[0].bytes);
    assert!(phone.take_outcome().is_none());
    phone.poll(750);
    assert_eq!(phone.take_outcome(), Some(Ok(50)));
}

#[test]
fn a_server_hello_with_an_all_zero_key_fails_the_dial() {
    let mut phone = engine(0x22, 9001);
    phone.note_intent(Intent::Dial);
    phone.push_connection_id(50);
    phone.push_ephemeral_secret(secret(0x40));
    phone
        .begin_dial(0, "desktop.example", &["127.0.0.1:9000".to_string()], 5_000)
        .unwrap();
    phone.drain_outbound();
    // A server hello signed by the claimed endpoint but carrying the all-zero
    // X25519 public key.
    let server = Identity::from_seed([0x91; 32]);
    let message = mizar_protocol::handshake_message(
        PacketType::ServerHello,
        50,
        &[0u8; 32],
        &server.endpoint_id,
    );
    let signature = server.sign(&message);
    let packet = mizar_protocol::hello(
        PacketType::ServerHello,
        50,
        &server.endpoint_id,
        &[0u8; 32],
        &signature,
    );
    phone.push_inbound(
        10,
        SocketAddr {
            host: "127.0.0.1".to_string(),
            port: 9000,
        },
        &packet,
    );
    assert_eq!(
        phone.take_outcome(),
        Some(Err(PunchEngineError::HandshakeFailed(
            "the far key did not agree"
        )))
    );
}

#[test]
fn a_formed_session_is_not_reported_as_a_timeout() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    desktop.note_intent(Intent::Accept);
    phone.note_intent(Intent::Dial);
    phone.push_connection_id(50);
    phone.push_ephemeral_secret(secret(0x40));
    desktop.push_ephemeral_secret(secret(0x91));
    phone
        .begin_dial(
            0,
            desktop.endpoint_id(),
            &["127.0.0.1:9000".to_string()],
            5_000,
        )
        .unwrap();
    exchange(&mut phone, &mut desktop, 0);
    phone.poll(100);
    desktop.poll(100);
    assert!(phone.take_outcome().is_none());
    assert!(desktop.take_incoming().is_none());
    commit(&mut phone, &mut desktop);
    assert_eq!(phone.take_outcome(), Some(Ok(50)));
    assert_eq!(desktop.take_incoming(), Some(50));
    assert!(phone.take_incoming().is_none());
}

#[test]
fn punched_sessions_carry_messages_both_ways() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    desktop.note_intent(Intent::Accept);
    phone.note_intent(Intent::Dial);
    phone.push_connection_id(50);
    phone.push_ephemeral_secret(secret(0x40));
    desktop.push_ephemeral_secret(secret(0x91));
    let desktop_id = desktop.endpoint_id().to_string();
    phone
        .begin_dial(0, &desktop_id, &["127.0.0.1:9000".to_string()], 5_000)
        .unwrap();
    exchange(&mut phone, &mut desktop, 0);
    commit(&mut phone, &mut desktop);
    assert_eq!(phone.take_outcome(), Some(Ok(50)));
    assert_eq!(desktop.take_incoming(), Some(50));

    phone.send(50, b"hello", 200).unwrap();
    exchange(&mut phone, &mut desktop, 200);
    assert_eq!(desktop.pop_message(50).unwrap(), b"hello");
    desktop.send(50, b"welcome", 200).unwrap();
    exchange(&mut desktop, &mut phone, 200);
    assert_eq!(phone.pop_message(50).unwrap(), b"welcome");

    let page: Vec<u8> = (0..3000)
        .map(|index| u8::try_from(index % 251).unwrap())
        .collect();
    phone.send(50, &page, 220).unwrap();
    exchange(&mut phone, &mut desktop, 220);
    assert_eq!(desktop.pop_message(50).unwrap(), page);

    desktop.poll(250);
    exchange(&mut desktop, &mut phone, 250);
    assert!(matches!(
        phone.health(),
        PunchHealth::Healthy { rtt_ms } if rtt_ms >= 0
    ));

    phone.close_session(50);
    exchange(&mut phone, &mut desktop, 260);
    assert_eq!(desktop.health(), PunchHealth::Unknown);
    assert!(desktop.pop_message(50).is_none());
}

#[test]
fn a_bad_server_signature_fails_the_dial() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    desktop.note_intent(Intent::Accept);
    phone.note_intent(Intent::Dial);
    phone.push_connection_id(50);
    phone.push_ephemeral_secret(secret(0x40));
    desktop.push_ephemeral_secret(secret(0x91));
    phone
        .begin_dial(
            0,
            desktop.endpoint_id(),
            &["127.0.0.1:9000".to_string()],
            5_000,
        )
        .unwrap();
    let hello = phone.drain_outbound();
    for packet in hello {
        desktop.push_inbound(0, phone.local_address().clone(), &packet.bytes);
    }
    let mut answer = desktop.drain_outbound();
    let last = answer[0].bytes.len() - 1;
    answer[0].bytes[last] ^= 1;
    phone.push_inbound(0, desktop.local_address().clone(), &answer[0].bytes);
    assert_eq!(
        phone.take_outcome(),
        Some(Err(PunchEngineError::HandshakeFailed(
            "the far signature did not verify"
        )))
    );
    assert!(phone.pop_message(50).is_none());
}

#[test]
fn a_bad_client_signature_is_ignored() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    desktop.note_intent(Intent::Accept);
    phone.note_intent(Intent::Dial);
    phone
        .begin_dial(
            0,
            desktop.endpoint_id(),
            &["127.0.0.1:9000".to_string()],
            5_000,
        )
        .unwrap();
    let mut hello = phone.drain_outbound();
    let last = hello[0].bytes.len() - 1;
    hello[0].bytes[last] ^= 1;
    desktop.push_inbound(0, phone.local_address().clone(), &hello[0].bytes);
    assert!(desktop.drain_outbound().is_empty());
    desktop.poll(150);
    assert!(desktop.take_incoming().is_none());
}

#[test]
fn a_repeated_client_hello_does_not_open_a_second_session() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    desktop.note_intent(Intent::Accept);
    phone.note_intent(Intent::Dial);
    phone.push_connection_id(50);
    phone.push_ephemeral_secret(secret(0x40));
    desktop.push_ephemeral_secret(secret(0x91));
    phone
        .begin_dial(
            0,
            desktop.endpoint_id(),
            &["127.0.0.1:9000".to_string()],
            5_000,
        )
        .unwrap();
    let hello = phone.drain_outbound();
    desktop.push_inbound(0, phone.local_address().clone(), &hello[0].bytes);
    desktop.push_inbound(10, phone.local_address().clone(), &hello[0].bytes);
    let answers = desktop.drain_outbound();
    assert_eq!(answers.len(), 2);
    assert!(answers
        .iter()
        .all(|packet| { parse_header(&packet.bytes).unwrap().kind == PacketType::ServerHello }));
    for packet in answers {
        phone.push_inbound(10, desktop.local_address().clone(), &packet.bytes);
    }
    commit(&mut phone, &mut desktop);
    assert_eq!(desktop.take_incoming(), Some(50));
    assert!(desktop.take_incoming().is_none());
}

#[test]
fn simultaneous_open_keeps_the_smaller_connection_id() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    desktop.note_intent(Intent::Dial);
    phone.note_intent(Intent::Dial);
    phone.push_connection_id(50);
    phone.push_ephemeral_secret(secret(0x40));
    phone.push_ephemeral_secret(secret(0x41));
    desktop.push_connection_id(100);
    desktop.push_ephemeral_secret(secret(0x90));
    desktop.push_ephemeral_secret(secret(0x91));
    phone
        .begin_dial(
            0,
            desktop.endpoint_id(),
            &["127.0.0.1:9000".to_string()],
            5_000,
        )
        .unwrap();
    desktop
        .begin_dial(
            0,
            phone.endpoint_id(),
            &["127.0.0.1:9001".to_string()],
            5_000,
        )
        .unwrap();
    exchange(&mut phone, &mut desktop, 0);
    assert_eq!(phone.take_outcome(), Some(Ok(50)));
    assert_eq!(desktop.take_outcome(), Some(Ok(50)));
    assert!(phone.take_incoming().is_none());
    assert!(desktop.take_incoming().is_none());
    phone.send(50, b"kept", 20).unwrap();
    exchange(&mut phone, &mut desktop, 20);
    assert_eq!(desktop.pop_message(50).unwrap(), b"kept");
}

#[test]
fn an_existing_session_is_adopted_instead_of_punched_again() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    desktop.note_intent(Intent::Accept);
    phone.note_intent(Intent::Dial);
    phone.push_connection_id(50);
    phone.push_ephemeral_secret(secret(0x40));
    desktop.push_ephemeral_secret(secret(0x91));
    let desktop_id = desktop.endpoint_id().to_string();
    phone
        .begin_dial(0, &desktop_id, &["127.0.0.1:9000".to_string()], 5_000)
        .unwrap();
    exchange(&mut phone, &mut desktop, 0);
    commit(&mut phone, &mut desktop);
    phone.take_outcome().unwrap().unwrap();
    desktop.take_incoming().unwrap();
    phone.drain_outbound();
    desktop.drain_outbound();
    let adopted = phone
        .begin_dial(300, &desktop_id, &["127.0.0.1:9000".to_string()], 5_000)
        .unwrap();
    assert_eq!(adopted, Some(50));
    assert!(phone.drain_outbound().is_empty());
}

#[test]
fn offers_stop_at_thirty_two() {
    let mut phone = engine(0x22, 9001);
    let candidates: Vec<Candidate> = (0..40)
        .map(|index| Candidate::new(CandidateKind::Host, format!("10.0.0.{index}"), 1, 0))
        .collect();
    phone.offer_candidates(0, &candidates);
    assert_eq!(phone.offered_count(), 32);
    phone.offer_candidates(10, &candidates);
    assert_eq!(phone.offered_count(), 32);
}

#[test]
fn only_an_accepting_engine_punches_back() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    phone.note_intent(Intent::Dial);
    phone.offer_candidates(
        0,
        &[Candidate::new(CandidateKind::Host, "127.0.0.1", 9000, 0)],
    );
    assert!(phone.drain_outbound().is_empty());

    desktop.note_intent(Intent::Accept);
    desktop.push_connection_id(70);
    desktop.offer_candidates(
        0,
        &[Candidate::new(CandidateKind::Host, "127.0.0.1", 9001, 0)],
    );
    let first = desktop.drain_outbound();
    assert_eq!(
        parse_header(&first[0].bytes).unwrap().kind,
        PacketType::ClientHello
    );
    desktop.poll(400);
    desktop.drain_outbound();
    desktop.offer_candidates(
        400,
        &[Candidate::new(CandidateKind::Host, "127.0.0.1", 9001, 0)],
    );
    let second = desktop.drain_outbound();
    assert_eq!(
        parse_header(&second[0].bytes).unwrap().kind,
        PacketType::ClientHello
    );
    assert_ne!(
        parse_header(&first[0].bytes).unwrap().connection_id,
        parse_header(&second[0].bytes).unwrap().connection_id
    );
}

#[test]
fn a_network_change_regathers_candidates_and_keeps_the_session() {
    let mut desktop = engine(0x11, 9000);
    let mut phone = engine(0x22, 9001);
    desktop.note_intent(Intent::Accept);
    phone.note_intent(Intent::Dial);
    phone.push_connection_id(50);
    phone.push_ephemeral_secret(secret(0x40));
    desktop.push_ephemeral_secret(secret(0x91));
    phone
        .begin_dial(
            0,
            desktop.endpoint_id(),
            &["127.0.0.1:9000".to_string()],
            5_000,
        )
        .unwrap();
    exchange(&mut phone, &mut desktop, 0);
    commit(&mut phone, &mut desktop);
    phone.take_outcome().unwrap().unwrap();
    desktop.take_incoming().unwrap();

    phone.network_changed(300, &["10.0.0.9".to_string()]);
    let candidates = phone.local_candidates();
    assert_eq!(candidates[0].address, "10.0.0.9");
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.address != "127.0.0.1"
                || candidate.kind != CandidateKind::Host)
    );
    phone.send(50, b"after the change", 320).unwrap();
    exchange(&mut phone, &mut desktop, 320);
    assert_eq!(desktop.pop_message(50).unwrap(), b"after the change");
}

#[test]
fn stun_records_a_reflexive_candidate_after_host() {
    let mut engine = PunchEngine::new(Identity::from_seed([7; 32]), policy());
    let server = SocketAddr {
        host: "127.0.0.1".to_string(),
        port: 3478,
    };
    engine
        .start(
            0,
            SocketAddr {
                host: "10.0.0.5".to_string(),
                port: 9001,
            },
            &["10.0.0.5".to_string()],
            std::slice::from_ref(&server),
        )
        .unwrap();
    assert!(engine.gathering(0));
    let request = engine.drain_outbound();
    assert_eq!(request.len(), 1);
    assert_eq!(request[0].destination, server);
    let response = stun_success(&request[0].bytes[8..20], [198, 51, 100, 23], 54321);
    engine.push_inbound(20, server, &response);
    assert!(!engine.gathering(20));
    let candidates = engine.local_candidates();
    assert_eq!(candidates[0].kind, CandidateKind::Host);
    assert_eq!(candidates[0].address, "10.0.0.5");
    let reflexive = candidates
        .iter()
        .find(|candidate| candidate.kind == CandidateKind::ServerReflexive)
        .unwrap();
    assert_eq!(reflexive.address, "198.51.100.23");
    assert_eq!(reflexive.port, 54321);
}

fn stun_success(transaction: &[u8], ip: [u8; 4], port: u16) -> Vec<u8> {
    let mut attribute = Vec::new();
    attribute.extend_from_slice(&0x0020u16.to_be_bytes());
    attribute.extend_from_slice(&8u16.to_be_bytes());
    attribute.extend_from_slice(&[0x00, 0x01]);
    let xport = port ^ u16::try_from(MAGIC_COOKIE >> 16).unwrap();
    attribute.extend_from_slice(&xport.to_be_bytes());
    let cookie = MAGIC_COOKIE.to_be_bytes();
    for (index, byte) in ip.iter().enumerate() {
        attribute.push(byte ^ cookie[index]);
    }
    let mut message = Vec::new();
    message.extend_from_slice(&0x0101u16.to_be_bytes());
    message.extend_from_slice(&u16::try_from(attribute.len()).unwrap().to_be_bytes());
    message.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
    message.extend_from_slice(transaction);
    message.extend_from_slice(&attribute);
    message
}
