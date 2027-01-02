//! One way to reach a paired computer.
//!
//! The three cases match `PairedHost.Endpoint` in MizarKit 1.0.4. A punched
//! route names the far side by key; the relay URL on that case is the signaling
//! room, not a fallback tunnel.

/// A route the reconnect planner can order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// Straight to `host:port`.
    Direct { authority: String },
    /// A punched connection negotiated through the relay's room.
    P2p {
        relay_base_url: String,
        endpoint_id: String,
    },
    /// Through a reverse tunnel.
    Relay { base_url: String },
}

impl Endpoint {
    pub fn direct(authority: impl Into<String>) -> Self {
        Self::Direct {
            authority: authority.into(),
        }
    }

    pub fn p2p(relay_base_url: impl Into<String>, endpoint_id: impl Into<String>) -> Self {
        Self::P2p {
            relay_base_url: relay_base_url.into(),
            endpoint_id: endpoint_id.into(),
        }
    }

    pub fn relay(base_url: impl Into<String>) -> Self {
        Self::Relay {
            base_url: base_url.into(),
        }
    }

    /// Whether this route reaches the computer on the operator's own network.
    ///
    /// Loopback is the simulator talking to the Mac and is not local. A punched
    /// route is direct data over the open internet, so it is not the LAN either.
    pub fn is_local_network(&self) -> bool {
        match self {
            Self::Direct { authority } => crate::local_network::is_local(authority),
            Self::P2p { .. } | Self::Relay { .. } => false,
        }
    }
}
