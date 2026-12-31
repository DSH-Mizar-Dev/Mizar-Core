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

/// Normalize what an operator typed into a bare https relay origin.
pub(crate) fn normalize_origin(origin: &str) -> Option<String> {
    let trimmed = origin.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let (scheme, rest) = with_scheme.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    if rest.contains('?') || rest.contains('#') {
        return None;
    }
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    if !path.is_empty() && path != "/" {
        return None;
    }
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let end = after_bracket.find(']')?;
        let host = &after_bracket[..end];
        if host.is_empty() {
            return None;
        }
        let remainder = &after_bracket[end + 1..];
        let port = if remainder.is_empty() {
            None
        } else {
            let port = remainder.strip_prefix(':')?;
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            Some(port)
        };
        (format!("[{}]", host.to_lowercase()), port)
    } else {
        let mut parts = authority.split(':');
        let host = parts.next().unwrap_or("");
        let port = parts.next();
        if parts.next().is_some() || host.is_empty() {
            return None;
        }
        if let Some(port) = port {
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
        }
        (host.to_lowercase(), port)
    };
    match port {
        Some(port) => Some(format!("https://{host}:{port}")),
        None => Some(format!("https://{host}")),
    }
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
    fn normalizes_and_rejects_relay_origins() {
        assert_eq!(
            normalize_origin("relay.example.com"),
            Some("https://relay.example.com".into())
        );
        assert_eq!(
            normalize_origin("  relay.example.com:8443  "),
            Some("https://relay.example.com:8443".into())
        );
        assert_eq!(
            normalize_origin("HTTPS://Relay.Example.COM/"),
            Some("https://relay.example.com".into())
        );
        assert_eq!(
            normalize_origin("https://[fd7a:115c:a1e0::1]:8443/"),
            Some("https://[fd7a:115c:a1e0::1]:8443".into())
        );
        for bad in [
            "",
            "   ",
            "http://relay.example.com",
            "https://",
            "https://relay.example.com/setup",
            "relay.example.com/path",
            "https://relay.example.com?pin=1",
            "https://relay.example.com#fragment",
            "https://user:pass@relay.example.com",
            "https://relay example.com",
        ] {
            assert_eq!(normalize_origin(bad), None, "input: {bad}");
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
