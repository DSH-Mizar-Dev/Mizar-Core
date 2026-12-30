//! Signaling frames over a scripted link. No socket.

use mizar_protocol::{encode_signal, Candidate, CandidateKind, Signal, SignalHello};
use mizar_runtime::{SignalLink, SignalLinkError};

fn hello() -> Signal {
    Signal::Hello(SignalHello {
        endpoint_id: "desktop".to_string(),
        candidates: vec![Candidate::new(CandidateKind::Host, "10.0.0.2", 9000, 0)],
        token: None,
    })
}

#[test]
fn a_hello_round_trips_as_text() {
    let mut sender = SignalLink::new();
    let mut receiver = SignalLink::new();
    sender.send(&hello()).unwrap();
    let outbound = sender.drain_outbound();
    assert_eq!(outbound.len(), 1);
    assert!(!outbound[0].contains("\"token\""));
    receiver.push_text(&outbound[0]);
    assert_eq!(receiver.pop(), Some(hello()));
    assert!(receiver.pop().is_none());
}

#[test]
fn bad_text_and_binary_are_not_fatal() {
    let mut link = SignalLink::new();
    link.push_text("not json");
    link.push_text("{\"v\":2,\"type\":\"hello\"}");
    link.push_binary();
    link.push_text(&encode_signal(&Signal::Bye {
        reason: "done".to_string(),
    }));
    assert_eq!(
        link.pop(),
        Some(Signal::Bye {
            reason: "done".to_string()
        })
    );
    assert!(!link.is_finished());
}

#[test]
fn close_refuses_later_sends_and_frames() {
    let mut link = SignalLink::new();
    link.close();
    link.close();
    assert_eq!(link.send(&hello()), Err(SignalLinkError::Closed));
    link.push_text("{\"v\":1,\"type\":\"bye\",\"reason\":\"x\"}");
    assert!(link.pop().is_none());
}

#[test]
fn a_transport_failure_ends_the_link() {
    let mut link = SignalLink::new();
    link.send(&hello()).unwrap();
    link.fail();
    assert_eq!(link.send(&hello()), Err(SignalLinkError::Failed));
    link.push_text("{\"v\":1,\"type\":\"bye\",\"reason\":\"x\"}");
    assert!(link.pop().is_none());
    assert_eq!(link.drain_outbound().len(), 1);
}
