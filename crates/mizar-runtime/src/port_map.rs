//! Asking a router for a UDP forward, without a socket.
//!
//! UPnP is tried first when the caller already has a description URL, or after
//! a scripted SSDP window when it does not. NAT-PMP is the fallback: three
//! attempts, 250 ms apart, and a malformed answer stops the retries. The caller
//! moves the HTTP replies and the datagrams. Nothing here binds a port.

use mizar_protocol::{
    add_port_mapping_body, decode_natpmp_response, encode_natpmp_request, parse_description,
    renew_interval_ms, ssdp_location, Candidate, CandidateKind, PortMapping, NATPMP_ATTEMPTS,
    NATPMP_PORT, NATPMP_RETRY_MS, SSDP_WINDOW_MS,
};

/// What the caller already knows about the gateway.
pub struct OpenerSpec {
    /// LAN address the router should forward to. `None` means there is no address.
    pub local_address: Option<String>,
    /// Local UDP port to forward.
    pub internal_port: u16,
    /// Requested lifetime. Zero asks for a permanent mapping.
    pub lifetime_seconds: u32,
    /// Known IGD description URL. When set, SSDP is not used.
    pub description_url: Option<String>,
    /// Gateway address for NAT-PMP. `None` skips that fallback.
    pub gateway: Option<String>,
}

/// One thing the opener wants sent.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OpenerOut {
    /// `GET` this description URL.
    HttpGet(String),
    /// `POST` this SOAP body. `soap_action` already includes the quotes.
    HttpPost {
        /// Control URL.
        url: String,
        /// Value of the `SOAPAction` header.
        soap_action: String,
        /// Envelope body.
        body: String,
    },
    /// Multicast the fixed `M-SEARCH`.
    Ssdp,
    /// UDP datagram for the NAT-PMP gateway.
    Natpmp {
        /// Gateway address.
        gateway: String,
        /// Gateway port, 5351.
        port: u16,
        /// Twelve-byte request.
        bytes: Vec<u8>,
    },
}

enum Phase {
    AwaitDescription {
        locations: Vec<String>,
        index: usize,
    },
    AwaitSoap,
    Ssdp {
        deadline_ms: u64,
        locations: Vec<String>,
    },
    Natpmp {
        sent: u8,
        wait_until_ms: u64,
    },
    Done,
}

/// Scripted UPnP-then-NAT-PMP opener.
pub struct PortOpener {
    local_address: String,
    internal_port: u16,
    lifetime_seconds: u32,
    gateway: Option<String>,
    phase: Phase,
    pending: Option<OpenerOut>,
    mapping: Option<PortMapping>,
}

impl PortOpener {
    /// An opener parked on its first request, or already finished when no LAN address exists.
    pub fn new(spec: OpenerSpec) -> Self {
        let Some(local_address) = spec.local_address else {
            return Self::finished(String::new(), spec);
        };
        let (phase, pending) = if let Some(url) = spec.description_url {
            (
                Phase::AwaitDescription {
                    locations: vec![url.clone()],
                    index: 0,
                },
                Some(OpenerOut::HttpGet(url)),
            )
        } else {
            (
                Phase::Ssdp {
                    deadline_ms: 0,
                    locations: Vec::new(),
                },
                None,
            )
        };
        Self {
            local_address,
            internal_port: spec.internal_port,
            lifetime_seconds: spec.lifetime_seconds,
            gateway: spec.gateway,
            phase,
            pending,
            mapping: None,
        }
    }

    /// Granted mapping, once a router agreed.
    pub fn mapping(&self) -> Option<PortMapping> {
        self.mapping
    }

    /// No further request will be produced.
    pub fn is_finished(&self) -> bool {
        matches!(self.phase, Phase::Done)
    }

    /// Next request. Time moves SSDP and NAT-PMP forward; HTTP waits for a reply.
    pub fn poll(&mut self, now_ms: u64) -> Option<OpenerOut> {
        if self.pending.is_some() {
            return self.pending.take();
        }
        self.advance(now_ms);
        self.pending.take()
    }

    /// An HTTP status and body for the outstanding GET or POST.
    pub fn push_http(&mut self, now_ms: u64, status: u16, body: &str) {
        let phase = std::mem::replace(&mut self.phase, Phase::Done);
        match phase {
            Phase::AwaitDescription { locations, index } => {
                self.on_description(now_ms, status, body, locations, index);
            }
            Phase::AwaitSoap => {
                if (200..300).contains(&status) {
                    self.finish_with(PortMapping {
                        external_port: self.internal_port,
                        lifetime_seconds: self.lifetime_seconds,
                    });
                } else {
                    self.send_natpmp(now_ms);
                }
            }
            other => self.phase = other,
        }
    }

    /// One SSDP reply. Duplicates and non-replies are ignored.
    pub fn push_ssdp(&mut self, text: &str) {
        let Phase::Ssdp { locations, .. } = &mut self.phase else {
            return;
        };
        let Some(url) = ssdp_location(text) else {
            return;
        };
        if !locations.iter().any(|existing| existing == &url) {
            locations.push(url);
        }
    }

    /// A NAT-PMP datagram. A refusal or a bad body ends the attempt.
    pub fn push_natpmp(&mut self, bytes: &[u8]) {
        if !matches!(self.phase, Phase::Natpmp { .. }) {
            return;
        }
        match decode_natpmp_response(bytes) {
            Ok(mapping) => self.finish_with(mapping),
            Err(_) => self.finish_none(),
        }
    }

    fn finished(local_address: String, spec: OpenerSpec) -> Self {
        Self {
            local_address,
            internal_port: spec.internal_port,
            lifetime_seconds: spec.lifetime_seconds,
            gateway: spec.gateway,
            phase: Phase::Done,
            pending: None,
            mapping: None,
        }
    }

    fn advance(&mut self, now_ms: u64) {
        let phase = std::mem::replace(&mut self.phase, Phase::Done);
        match phase {
            Phase::Ssdp {
                deadline_ms: 0,
                locations,
            } => {
                self.phase = Phase::Ssdp {
                    deadline_ms: now_ms.saturating_add(SSDP_WINDOW_MS),
                    locations,
                };
                self.pending = Some(OpenerOut::Ssdp);
            }
            Phase::Ssdp {
                deadline_ms,
                locations,
            } if now_ms >= deadline_ms => {
                self.begin_describe(locations, now_ms);
            }
            Phase::Ssdp {
                deadline_ms,
                locations,
            } => {
                self.phase = Phase::Ssdp {
                    deadline_ms,
                    locations,
                };
            }
            Phase::Natpmp {
                sent,
                wait_until_ms,
            } if sent > 0 && now_ms >= wait_until_ms => {
                if sent >= NATPMP_ATTEMPTS {
                    self.finish_none();
                } else {
                    self.phase = Phase::Natpmp {
                        sent,
                        wait_until_ms,
                    };
                    self.send_natpmp(now_ms);
                }
            }
            other => self.phase = other,
        }
    }

    fn on_description(
        &mut self,
        now_ms: u64,
        status: u16,
        body: &str,
        locations: Vec<String>,
        index: usize,
    ) {
        if (200..300).contains(&status) {
            if let Some(location) = locations.get(index) {
                if let Some(device) = parse_description(body, location) {
                    let service_type = device.service_type;
                    self.pending = Some(OpenerOut::HttpPost {
                        url: device.control_url,
                        soap_action: format!("\"{service_type}#AddPortMapping\""),
                        body: add_port_mapping_body(
                            &service_type,
                            self.internal_port,
                            self.internal_port,
                            &self.local_address,
                            self.lifetime_seconds,
                        ),
                    });
                    self.phase = Phase::AwaitSoap;
                    return;
                }
            }
        }
        let next = index.saturating_add(1);
        if next < locations.len() {
            let url = locations[next].clone();
            self.phase = Phase::AwaitDescription {
                locations,
                index: next,
            };
            self.pending = Some(OpenerOut::HttpGet(url));
        } else {
            self.send_natpmp(now_ms);
        }
    }

    fn begin_describe(&mut self, locations: Vec<String>, now_ms: u64) {
        if locations.is_empty() {
            self.send_natpmp(now_ms);
            return;
        }
        let url = locations[0].clone();
        self.phase = Phase::AwaitDescription {
            locations,
            index: 0,
        };
        self.pending = Some(OpenerOut::HttpGet(url));
    }

    fn send_natpmp(&mut self, now_ms: u64) {
        let Some(gateway) = self.gateway.clone() else {
            self.finish_none();
            return;
        };
        let sent = match self.phase {
            Phase::Natpmp { sent, .. } => sent.saturating_add(1),
            _ => 1,
        };
        self.phase = Phase::Natpmp {
            sent,
            wait_until_ms: now_ms.saturating_add(NATPMP_RETRY_MS),
        };
        self.pending = Some(OpenerOut::Natpmp {
            gateway,
            port: NATPMP_PORT,
            bytes: encode_natpmp_request(
                self.internal_port,
                self.internal_port,
                self.lifetime_seconds,
            )
            .to_vec(),
        });
    }

    fn finish_with(&mut self, mapping: PortMapping) {
        self.mapping = Some(mapping);
        self.phase = Phase::Done;
        self.pending = None;
    }

    fn finish_none(&mut self) {
        self.mapping = None;
        self.phase = Phase::Done;
        self.pending = None;
    }
}

/// A mapped candidate paired with the STUN address, renewed at half the lease.
pub struct MappingLease {
    address: String,
    port: u16,
    interval_ms: u64,
    next_renew_ms: u64,
}

impl MappingLease {
    /// Pair `address` with the granted port. A zero lifetime does not schedule a renew.
    pub fn adopt(now_ms: u64, address: &str, mapping: PortMapping) -> Self {
        let interval_ms = renew_interval_ms(mapping.lifetime_seconds);
        Self {
            address: address.to_string(),
            port: mapping.external_port,
            interval_ms,
            next_renew_ms: now_ms.saturating_add(interval_ms),
        }
    }

    /// Server-reflexive candidate with local preference 1.
    pub fn candidate(&self) -> Candidate {
        Candidate::new(
            CandidateKind::ServerReflexive,
            self.address.clone(),
            self.port,
            1,
        )
    }

    /// The half-lease timer has fired. A permanent mapping never does.
    pub fn renew_due(&self, now_ms: u64) -> bool {
        self.interval_ms > 0 && now_ms >= self.next_renew_ms
    }

    /// Keep the original interval. Only the external port changes.
    pub fn renewed(&mut self, now_ms: u64, mapping: PortMapping) {
        self.port = mapping.external_port;
        if self.interval_ms > 0 {
            self.next_renew_ms = now_ms.saturating_add(self.interval_ms);
        }
    }
}
