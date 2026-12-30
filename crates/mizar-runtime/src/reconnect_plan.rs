//! Which route a reconnect should try, and in what order.
//!
//! Port of `ReconnectPlan.swift`. The route that was working stays first for an
//! ordinary reconnect. The rest of the pairing follows it, so a failed route
//! falls through inside the same reconnect. A dead local link asks for the
//! relay first. A foreground return starts from the pairing's own order.

use crate::endpoint::Endpoint;
use crate::route_policy;

/// How a reconnect orders its routes, and how many attempts it gets.
pub struct ReconnectPlan;

impl ReconnectPlan {
    /// Distinct routes, in the order to try them.
    ///
    /// `allowing_local_network` is 局域网优先. `allowing_direct_path` is 直连.
    /// Both default to allowed at the call site that matches a fresh plan.
    pub fn routes(
        endpoints: &[Endpoint],
        active: Option<&Endpoint>,
        trying_every_route: bool,
        preferring_relay: bool,
        allowing_local_network: bool,
        allowing_direct_path: bool,
    ) -> Vec<Endpoint> {
        let permitted = |endpoint: &Endpoint| {
            route_policy::allows(endpoint, allowing_local_network, allowing_direct_path)
        };
        let endpoints: Vec<Endpoint> = endpoints
            .iter()
            .filter(|endpoint| permitted(endpoint))
            .cloned()
            .collect();
        let active = active.and_then(|current| permitted(current).then(|| current.clone()));

        let ordered = if trying_every_route && !endpoints.is_empty() {
            endpoints
        } else if let Some(active) = active {
            let mut ordered = vec![active.clone()];
            ordered.extend(endpoints.into_iter().filter(|endpoint| endpoint != &active));
            ordered
        } else {
            endpoints
        };

        let mut unique = Vec::new();
        for endpoint in ordered {
            if !unique.contains(&endpoint) {
                unique.push(endpoint);
            }
        }

        if !preferring_relay {
            return unique;
        }
        let mut relayed = Vec::new();
        let mut other = Vec::new();
        for endpoint in unique {
            if Self::is_relay(&endpoint) {
                relayed.push(endpoint);
            } else {
                other.push(endpoint);
            }
        }
        relayed.extend(other);
        relayed
    }

    /// How many attempts one reconnect call gets. At least one.
    ///
    /// A patient reconnect gets eight. An ordinary one gets one attempt per
    /// route when there is more than one, and three when there is only one.
    pub fn attempts(route_count: usize, patient: bool) -> usize {
        if patient {
            return 8;
        }
        if route_count <= 1 {
            3
        } else {
            route_count
        }
    }

    pub fn is_relay(endpoint: &Endpoint) -> bool {
        matches!(endpoint, Endpoint::Relay { .. })
    }

    pub fn is_direct(endpoint: &Endpoint) -> bool {
        matches!(endpoint, Endpoint::Direct { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct() -> Endpoint {
        Endpoint::direct("192.168.1.42:19390")
    }

    fn relay() -> Endpoint {
        Endpoint::relay("https://relay.example.com/r/ROOM")
    }

    fn plan(endpoints: &[Endpoint], active: Option<&Endpoint>) -> Vec<Endpoint> {
        ReconnectPlan::routes(endpoints, active, false, false, true, true)
    }

    #[test]
    fn only_the_local_route_is_direct() {
        let punched = Endpoint::p2p("https://relay.example.com/r/ROOM", "key");
        assert!(ReconnectPlan::is_direct(&direct()));
        assert!(!ReconnectPlan::is_direct(&relay()));
        assert!(!ReconnectPlan::is_direct(&punched));
    }

    #[test]
    fn last_working_first() {
        let endpoints = [direct(), relay()];
        assert_eq!(plan(&endpoints, Some(&direct())), vec![direct(), relay()]);
        assert_eq!(plan(&endpoints, Some(&relay())), vec![relay(), direct()]);
    }

    #[test]
    fn relay_first_after_local_failure() {
        let endpoints = [direct(), relay()];
        assert_eq!(
            ReconnectPlan::routes(&endpoints, Some(&direct()), false, true, true, true),
            vec![relay(), direct()]
        );
        assert_eq!(
            ReconnectPlan::routes(&endpoints, Some(&relay()), false, true, true, true),
            vec![relay(), direct()]
        );
    }

    #[test]
    fn every_route_starts_from_the_host_order() {
        let endpoints = [direct(), relay()];
        assert_eq!(
            ReconnectPlan::routes(&endpoints, Some(&relay()), true, false, true, true),
            vec![direct(), relay()]
        );
    }

    #[test]
    fn active_route_not_in_the_pairing() {
        let moved = Endpoint::direct("192.168.1.99:19390");
        let endpoints = [direct(), relay()];
        assert_eq!(
            plan(&endpoints, Some(&moved)),
            vec![moved, direct(), relay()]
        );
    }

    #[test]
    fn no_duplicates() {
        let endpoints = [direct(), relay()];
        assert_eq!(plan(&endpoints, Some(&direct())), vec![direct(), relay()]);
        let orphan = Endpoint::direct("10.0.0.9:19390");
        assert_eq!(plan(&[], Some(&orphan)), vec![orphan]);
    }

    #[test]
    fn fallbacks() {
        let endpoints = [direct(), relay()];
        assert_eq!(plan(&endpoints, None), vec![direct(), relay()]);
        assert_eq!(plan(&[relay()], None), vec![relay()]);
        assert!(plan(&[], None).is_empty());
    }

    #[test]
    fn attempt_counts() {
        assert_eq!(ReconnectPlan::attempts(1, false), 3);
        assert_eq!(ReconnectPlan::attempts(2, false), 2);
        assert!(ReconnectPlan::attempts(0, false) >= 1);
        assert_eq!(ReconnectPlan::attempts(2, true), 8);
    }

    #[test]
    fn relay_detection() {
        assert!(ReconnectPlan::is_relay(&relay()));
        assert!(!ReconnectPlan::is_relay(&direct()));
    }

    #[test]
    fn punched_route_follows_the_direct_switch() {
        let direct = Endpoint::direct("192.168.1.5:19390");
        let punched = Endpoint::p2p("https://relay.example.com/r/ROOM", "KEY");
        let relay = Endpoint::relay("https://relay.example.com/r/ROOM");
        let endpoints = [direct.clone(), punched.clone(), relay.clone()];
        assert_eq!(
            ReconnectPlan::routes(&endpoints, None, false, false, true, true),
            vec![direct.clone(), punched.clone(), relay.clone()]
        );
        assert_eq!(ReconnectPlan::attempts(3, false), 3);
        assert_eq!(
            ReconnectPlan::routes(&endpoints, None, false, false, true, false),
            vec![direct.clone(), relay.clone()]
        );
        assert_eq!(
            ReconnectPlan::routes(&endpoints, Some(&punched), false, false, true, false),
            vec![direct.clone(), relay.clone()]
        );
        let routes = ReconnectPlan::routes(&endpoints, Some(&direct), false, true, true, true);
        assert_eq!(routes.first(), Some(&relay));
        assert!(routes.contains(&punched));
        assert_eq!(routes, vec![relay, direct, punched]);
    }

    #[test]
    fn local_network_switch_drops_the_lan_and_keeps_loopback_policy() {
        let direct = Endpoint::direct("192.168.1.5:19390");
        let punched = Endpoint::p2p("https://relay.example.com/r/ROOM", "KEY");
        let relay = Endpoint::relay("https://relay.example.com/r/ROOM");
        let pair = [direct.clone(), relay.clone()];
        assert_eq!(
            ReconnectPlan::routes(&pair, None, false, false, false, true),
            vec![relay.clone()]
        );
        assert_eq!(
            ReconnectPlan::routes(&pair, Some(&direct), false, false, false, true),
            vec![relay.clone()]
        );
        let all = [direct.clone(), punched.clone(), relay.clone()];
        assert_eq!(
            ReconnectPlan::routes(&all, None, false, false, false, false),
            vec![relay.clone()]
        );
        assert_eq!(
            ReconnectPlan::routes(&all, None, false, false, true, false),
            vec![direct.clone(), relay.clone()]
        );
        assert_eq!(
            ReconnectPlan::routes(&all, None, false, false, false, true),
            vec![punched, relay]
        );
        assert!(ReconnectPlan::routes(
            std::slice::from_ref(&direct),
            Some(&direct),
            false,
            false,
            false,
            true,
        )
        .is_empty());
    }

    #[test]
    fn endpoint_local_network_matches_the_address_rule() {
        assert!(Endpoint::direct("192.168.1.42:19390").is_local_network());
        assert!(!Endpoint::direct("127.0.0.1:19395").is_local_network());
        assert!(!Endpoint::relay("https://relay.example.com/r/ROOM").is_local_network());
        assert!(!Endpoint::p2p("https://relay.example.com/r/ROOM", "KEY").is_local_network());
    }
}
