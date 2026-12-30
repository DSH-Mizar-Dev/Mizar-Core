//! Port mapping without a router: scripted HTTP, SSDP text, and NAT-PMP bytes.

use mizar_protocol::{encode_natpmp_request, CandidateKind, Identity, PortMapping, MAGIC_COOKIE};
use mizar_runtime::{Intent, OpenerOut, OpenerSpec, Policy, PortOpener, PunchEngine, SocketAddr};

fn spec(description_url: Option<&str>, gateway: Option<&str>) -> OpenerSpec {
    OpenerSpec {
        local_address: Some("192.168.1.20".to_string()),
        internal_port: 14_000,
        lifetime_seconds: 3_600,
        description_url: description_url.map(str::to_string),
        gateway: gateway.map(str::to_string),
    }
}

fn description(control: &str) -> String {
    format!(
        "<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>{control}</controlURL></service>"
    )
}

fn natpmp_ok(external_port: u16, lifetime: u32) -> Vec<u8> {
    let mut response = vec![0, 0x80, 0, 0, 0, 0, 0, 1, 0, 0];
    response.extend_from_slice(&external_port.to_be_bytes());
    response.extend_from_slice(&lifetime.to_be_bytes());
    response
}

#[test]
fn upnp_grants_the_port_we_asked_for() {
    let mut opener = PortOpener::new(spec(
        Some("http://192.168.1.1:49000/igd.xml"),
        Some("192.168.1.1"),
    ));
    let OpenerOut::HttpGet(url) = opener.poll(0).unwrap() else {
        panic!("description first");
    };
    assert_eq!(url, "http://192.168.1.1:49000/igd.xml");
    opener.push_http(1, 200, &description("/ctl"));
    let OpenerOut::HttpPost {
        url,
        soap_action,
        body,
    } = opener.poll(1).unwrap()
    else {
        panic!("soap next");
    };
    assert_eq!(url, "http://192.168.1.1:49000/ctl");
    assert_eq!(
        soap_action,
        "\"urn:schemas-upnp-org:service:WANIPConnection:1#AddPortMapping\""
    );
    assert!(body.contains("<NewInternalClient>192.168.1.20</NewInternalClient>"));
    opener.push_http(2, 200, "");
    assert_eq!(
        opener.mapping(),
        Some(PortMapping {
            external_port: 14_000,
            lifetime_seconds: 3_600,
        })
    );
    assert!(opener.is_finished());
    assert!(opener.poll(3).is_none());
}

#[test]
fn a_soap_refusal_falls_through_to_natpmp_and_keeps_the_router_port() {
    let mut opener = PortOpener::new(spec(
        Some("http://192.168.1.1/igd.xml"),
        Some("192.168.1.1"),
    ));
    opener.poll(0);
    opener.push_http(0, 200, &description("http://192.168.1.1/ctl"));
    opener.poll(0);
    opener.push_http(10, 500, "<errorCode>718</errorCode>");
    let OpenerOut::Natpmp {
        gateway,
        port,
        bytes,
    } = opener.poll(10).unwrap()
    else {
        panic!("nat-pmp");
    };
    assert_eq!(gateway, "192.168.1.1");
    assert_eq!(port, 5351);
    assert_eq!(bytes, encode_natpmp_request(14_000, 14_000, 3_600).to_vec());
    opener.push_natpmp(&natpmp_ok(40_000, 120));
    assert_eq!(
        opener.mapping(),
        Some(PortMapping {
            external_port: 40_000,
            lifetime_seconds: 120,
        })
    );
}

#[test]
fn a_bad_natpmp_answer_does_not_retry_and_silence_stops_after_three() {
    let mut refused = PortOpener::new(spec(Some("http://gw/igd.xml"), Some("10.0.0.1")));
    refused.poll(0);
    refused.push_http(0, 404, "");
    refused.poll(0).unwrap();
    refused.push_natpmp(&[0, 0x80, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(refused.mapping().is_none());
    assert!(refused.is_finished());

    let mut silent = PortOpener::new(spec(Some("http://gw/igd.xml"), Some("10.0.0.1")));
    silent.poll(0);
    silent.push_http(0, 404, "");
    assert!(silent.poll(0).is_some());
    assert!(silent.poll(249).is_none());
    assert!(silent.poll(250).is_some());
    assert!(silent.poll(499).is_none());
    assert!(silent.poll(500).is_some());
    assert!(silent.poll(749).is_none());
    assert!(silent.poll(750).is_none());
    assert!(silent.mapping().is_none());
    assert!(silent.is_finished());
}

#[test]
fn ssdp_is_skipped_when_a_description_url_was_given_and_required_without_one() {
    let mut named = PortOpener::new(spec(Some("http://gw/igd.xml"), None));
    assert!(matches!(named.poll(0), Some(OpenerOut::HttpGet(_))));
    named.push_http(0, 404, "");
    assert!(named.poll(0).is_none());
    assert!(named.is_finished());

    let mut discovered = PortOpener::new(spec(None, Some("10.0.0.1")));
    assert!(matches!(discovered.poll(0), Some(OpenerOut::Ssdp)));
    discovered.push_ssdp("HTTP/1.1 200 OK\r\nLocation: http://10.0.0.1/igd.xml\r\n\r\n");
    discovered.push_ssdp("HTTP/1.1 200 OK\r\nLocation: http://10.0.0.1/igd.xml\r\n\r\n");
    assert_eq!(
        discovered.poll(2_000),
        Some(OpenerOut::HttpGet("http://10.0.0.1/igd.xml".to_string()))
    );
}

#[test]
fn no_lan_address_finishes_without_a_request() {
    let mut opener = PortOpener::new(OpenerSpec {
        local_address: None,
        internal_port: 1,
        lifetime_seconds: 0,
        description_url: Some("http://gw/igd.xml".to_string()),
        gateway: Some("10.0.0.1".to_string()),
    });
    assert!(opener.poll(0).is_none());
    assert!(opener.mapping().is_none());
    assert!(opener.is_finished());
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

fn engine_with_reflexive() -> PunchEngine {
    let mut engine = PunchEngine::new(Identity::from_seed([9; 32]), policy());
    let server = SocketAddr {
        host: "127.0.0.1".to_string(),
        port: 3478,
    };
    engine
        .start(
            0,
            SocketAddr {
                host: "10.0.0.5".to_string(),
                port: 14_000,
            },
            &["10.0.0.5".to_string()],
            std::slice::from_ref(&server),
        )
        .unwrap();
    let request = engine.drain_outbound();
    let response = stun_success(&request[0].bytes[8..20], [198, 51, 100, 23], 54_321);
    engine.push_inbound(20, server, &response);
    engine
}

#[test]
fn a_mapping_pairs_the_reflexive_address_and_a_failed_renew_drops_it() {
    let mut engine = engine_with_reflexive();
    assert!(engine.note_port_mapping(
        20,
        PortMapping {
            external_port: 40_000,
            lifetime_seconds: 10,
        }
    ));
    let candidates = engine.local_candidates();
    assert_eq!(candidates[0].kind, CandidateKind::Host);
    assert_eq!(candidates[1].port, 40_000);
    assert_eq!(candidates[1].address, "198.51.100.23");
    assert!(candidates[1].priority > candidates[2].priority);
    assert_eq!(candidates[2].port, 54_321);
    assert!(!engine.mapping_renew_due(5_019));
    assert!(engine.mapping_renew_due(5_020));
    engine.note_mapping_renewed(
        5_020,
        PortMapping {
            external_port: 40_001,
            lifetime_seconds: 10,
        },
    );
    assert_eq!(engine.local_candidates()[1].port, 40_001);
    assert!(!engine.mapping_renew_due(10_019));
    assert!(engine.mapping_renew_due(10_020));
    engine.note_mapping_failed();
    assert!(engine
        .local_candidates()
        .iter()
        .all(|candidate| candidate.port != 40_001));
}

#[test]
fn a_permanent_mapping_does_not_renew_and_a_missing_reflexive_is_declined() {
    let mut engine = engine_with_reflexive();
    assert!(engine.note_port_mapping(
        20,
        PortMapping {
            external_port: 9,
            lifetime_seconds: 0,
        }
    ));
    assert!(!engine.mapping_renew_due(1_000_000));
    engine.network_changed(30, &["10.0.0.8".to_string()]);
    assert!(engine
        .local_candidates()
        .iter()
        .all(|candidate| candidate.port != 9));
    engine.note_mapping_renewed(
        30,
        PortMapping {
            external_port: 9,
            lifetime_seconds: 0,
        },
    );
    assert!(engine
        .local_candidates()
        .iter()
        .any(|candidate| candidate.port == 9 && candidate.address == "198.51.100.23"));

    let mut bare = PunchEngine::new(Identity::from_seed([3; 32]), policy());
    bare.note_intent(Intent::Dial);
    assert!(!bare.note_port_mapping(
        0,
        PortMapping {
            external_port: 1,
            lifetime_seconds: 1,
        }
    ));
}
