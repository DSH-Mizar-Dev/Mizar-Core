//! Route policy and reconnect ordering bridge for `MizarKit`.
//!
//! The rules live in `mizar-runtime`; this converts the UniFFI route enum to
//! the runtime endpoint type and back.

use mizar_runtime::{allowed as route_allowed, allows as route_allows, Endpoint, ReconnectPlan};

/// One way to reach a paired computer.
#[derive(uniffi::Enum, Clone, Debug, Eq, PartialEq)]
pub enum RouteEndpoint {
    /// Straight to `host:port`.
    Direct {
        /// Host and port.
        authority: String,
    },
    /// A punched connection negotiated through the relay's room.
    P2p {
        /// Signaling room base URL.
        relay_base_url: String,
        /// Far endpoint key.
        endpoint_id: String,
    },
    /// Through a reverse tunnel.
    Relay {
        /// Relay base URL.
        base_url: String,
    },
}

impl RouteEndpoint {
    pub(crate) fn to_endpoint(&self) -> Endpoint {
        match self {
            Self::Direct { authority } => Endpoint::direct(authority.clone()),
            Self::P2p {
                relay_base_url,
                endpoint_id,
            } => Endpoint::p2p(relay_base_url.clone(), endpoint_id.clone()),
            Self::Relay { base_url } => Endpoint::relay(base_url.clone()),
        }
    }

    pub(crate) fn from_endpoint(endpoint: &Endpoint) -> Self {
        match endpoint {
            Endpoint::Direct { authority } => Self::Direct {
                authority: authority.clone(),
            },
            Endpoint::P2p {
                relay_base_url,
                endpoint_id,
            } => Self::P2p {
                relay_base_url: relay_base_url.clone(),
                endpoint_id: endpoint_id.clone(),
            },
            Endpoint::Relay { base_url } => Self::Relay {
                base_url: base_url.clone(),
            },
        }
    }
}

pub(crate) fn allows(
    endpoint: &RouteEndpoint,
    local_network_first: bool,
    direct_connection: bool,
) -> bool {
    route_allows(
        &endpoint.to_endpoint(),
        local_network_first,
        direct_connection,
    )
}

pub(crate) fn allowed(
    endpoints: &[RouteEndpoint],
    local_network_first: bool,
    direct_connection: bool,
) -> Vec<RouteEndpoint> {
    let runtime: Vec<Endpoint> = endpoints.iter().map(RouteEndpoint::to_endpoint).collect();
    route_allowed(&runtime, local_network_first, direct_connection)
        .iter()
        .map(RouteEndpoint::from_endpoint)
        .collect()
}

pub(crate) fn reconnect_routes(
    endpoints: &[RouteEndpoint],
    active: Option<&RouteEndpoint>,
    trying_every_route: bool,
    preferring_relay: bool,
    allowing_local_network: bool,
    allowing_direct_path: bool,
) -> Vec<RouteEndpoint> {
    let runtime: Vec<Endpoint> = endpoints.iter().map(RouteEndpoint::to_endpoint).collect();
    let active = active.map(RouteEndpoint::to_endpoint);
    ReconnectPlan::routes(
        &runtime,
        active.as_ref(),
        trying_every_route,
        preferring_relay,
        allowing_local_network,
        allowing_direct_path,
    )
    .iter()
    .map(RouteEndpoint::from_endpoint)
    .collect()
}

pub(crate) fn reconnect_attempts(route_count: u32, patient: bool) -> u32 {
    ReconnectPlan::attempts(route_count as usize, patient) as u32
}

pub(crate) fn reconnect_is_relay(endpoint: &RouteEndpoint) -> bool {
    ReconnectPlan::is_relay(&endpoint.to_endpoint())
}

pub(crate) fn reconnect_is_direct(endpoint: &RouteEndpoint) -> bool {
    ReconnectPlan::is_direct(&endpoint.to_endpoint())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct() -> RouteEndpoint {
        RouteEndpoint::Direct {
            authority: "192.168.1.42:19390".into(),
        }
    }

    fn relay() -> RouteEndpoint {
        RouteEndpoint::Relay {
            base_url: "https://relay.example.com/r/ROOM".into(),
        }
    }

    #[test]
    fn policy_and_reconnect_order_follow_the_runtime() {
        assert!(!allows(&direct(), false, false));
        assert!(allows(&direct(), true, false));
        assert!(allows(&relay(), false, false));
        let routes = reconnect_routes(
            &[direct(), relay()],
            Some(&direct()),
            false,
            true,
            true,
            true,
        );
        assert_eq!(routes, vec![relay(), direct()]);
        assert_eq!(reconnect_attempts(2, false), 2);
        assert_eq!(reconnect_attempts(1, false), 3);
        assert_eq!(reconnect_attempts(2, true), 8);
        assert!(reconnect_is_relay(&relay()));
        assert!(!reconnect_is_relay(&direct()));
        assert!(reconnect_is_direct(&direct()));
    }
}
