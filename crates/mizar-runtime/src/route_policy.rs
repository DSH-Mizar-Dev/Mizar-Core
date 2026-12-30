//! Which of a pairing's routes the operator's switches allow.
//!
//! Relay is always allowed. Loopback stays allowed when 局域网优先 is off,
//! because it is this device, not the local network. A real LAN address and a
//! punched route follow their own switches.

use crate::endpoint::Endpoint;
use crate::local_network;

/// Whether one route may be dialled.
pub fn allows(endpoint: &Endpoint, local_network_first: bool, direct_connection: bool) -> bool {
    match endpoint {
        Endpoint::Direct { authority } => {
            local_network_first || local_network::is_loopback(authority)
        }
        Endpoint::P2p { .. } => direct_connection,
        Endpoint::Relay { .. } => true,
    }
}

/// The routes that are allowed, keeping the caller's order.
pub fn allowed(
    endpoints: &[Endpoint],
    local_network_first: bool,
    direct_connection: bool,
) -> Vec<Endpoint> {
    endpoints
        .iter()
        .filter(|endpoint| allows(endpoint, local_network_first, direct_connection))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Endpoint, Endpoint, Endpoint) {
        (
            Endpoint::direct("192.168.1.5:19390"),
            Endpoint::p2p("https://relay.example.com/r/ROOM", "KEY"),
            Endpoint::relay("https://relay.example.com/r/ROOM"),
        )
    }

    #[test]
    fn single_route_policy() {
        let (direct, punched, relay) = sample();
        assert!(!allows(&direct, false, false));
        assert!(allows(&direct, true, false));
        assert!(!allows(&punched, true, false));
        assert!(allows(&punched, false, true));
        assert!(allows(&relay, false, false));
        let loopback = Endpoint::direct("127.0.0.1:19390");
        assert!(allows(&loopback, false, false));
    }
}
