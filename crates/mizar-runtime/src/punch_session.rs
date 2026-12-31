//! One punched session: reliable, ordered messages over `MZP1` datagrams.
//!
//! This is the subset of the phone's `MizarNetSession` that does not own a
//! socket. The caller moves datagrams and advances `now_ms`. Retransmit, ack,
//! and keepalive timers are checked at those instants. Nothing here sleeps or
//! binds a port.

use std::collections::{BTreeMap, HashSet, VecDeque};

use mizar_protocol::{
    ack_packet, close_packet, data_packet, handshake_message, header, hello, keepalive, open_data,
    parse_acks, parse_close, parse_data, parse_header, parse_hello, seal_data, session_keys,
    session_salt, x25519, x25519_public, Identity, PacketType, MAX_ACKS,
};

const ACK_INTERVAL_MS: u64 = 25;
const RETRANSMIT_INTERVAL_MS: u64 = 100;
const IDLE_AFTER_MS: u64 = 66_000;
const MAX_ATTEMPTS: u32 = 8;
const UNACKED_CAPACITY: usize = 512;
const REORDER_LIMIT: usize = 64;
const RECENT_LIMIT: usize = 64;
const DEFAULT_CHUNK_BYTES: usize = 1024;
const DEFAULT_KEEPALIVE_MS: u64 = 22_000;

/// `send` was called after the session closed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionClosed;

/// Which side sealed which direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PunchRole {
    /// This side sent the client hello.
    Dialer,
    /// This side answered with the server hello.
    Acceptor,
}

/// What `health` reports. Loss figures match the phone session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PunchHealth {
    /// No round-trip sample yet.
    Unknown,
    /// Acks are arriving and the idle timer is quiet.
    Healthy { rtt_ms: i64 },
    /// Idle, stalled, closed, or more than eight packets are unacked.
    Degraded { rtt_ms: i64, loss_percent: u8 },
}

/// A parsed hello whose signature matches the endpoint id inside it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VerifiedHello {
    /// Connection id from the packet header.
    pub connection_id: u64,
    /// `clientHello` or `serverHello`.
    pub kind: PacketType,
    /// Endpoint id that signed the handshake bytes.
    pub endpoint_id: String,
    /// 32-byte X25519 ephemeral public key.
    pub ephemeral_public: [u8; 32],
}

/// Inputs for a session whose handshake has already been checked.
pub struct PunchOpen<'a> {
    /// Dialer or acceptor. Selects the seal key.
    pub role: PunchRole,
    /// Multiplexing id. Both sides use the dialer's value.
    pub connection_id: u64,
    /// Local endpoint id, mixed into the session salt.
    pub local_endpoint_id: &'a str,
    /// Remote endpoint id, mixed into the session salt.
    pub remote_endpoint_id: &'a str,
    /// Local X25519 ephemeral secret.
    pub local_ephemeral_secret: &'a [u8; 32],
    /// Remote X25519 ephemeral public key.
    pub remote_ephemeral_public: &'a [u8; 32],
    /// Clock at construction. Timers are scheduled from here.
    pub now_ms: u64,
    /// `true` when this side's punch created the connection id.
    pub from_own_punch: bool,
    /// Plaintext bytes per data packet. `0` selects 1024.
    pub chunk_bytes: usize,
    /// Keepalive period. `0` selects 22 seconds.
    pub keepalive_ms: u64,
}

#[derive(Clone, Debug)]
struct Pending {
    packet: Vec<u8>,
    sent_at_ms: u64,
    attempts: u32,
}

#[derive(Clone, Debug)]
struct Buffered {
    message_length: usize,
    chunk: Vec<u8>,
}

/// Reliable messages over punch datagrams.
pub struct PunchSession {
    role: PunchRole,
    /// Connection id copied onto every packet.
    pub connection_id: u64,
    /// Far endpoint, as named at open.
    pub remote_endpoint_id: String,
    /// Local ephemeral public key, for the hello this side answers with.
    pub local_ephemeral_public: [u8; 32],
    /// Whether the local punch allocated the connection id.
    pub from_own_punch: bool,
    seal: [u8; 32],
    open_key: [u8; 32],
    chunk_bytes: usize,
    keepalive_ms: u64,
    now_ms: u64,
    next_ack_ms: u64,
    next_retransmit_ms: u64,
    next_keepalive_ms: u64,
    outgoing: u32,
    unacked: BTreeMap<u32, Pending>,
    expected: u32,
    reorder: BTreeMap<u32, Buffered>,
    incoming: Vec<u8>,
    incoming_length: Option<usize>,
    recent: VecDeque<u32>,
    received: HashSet<u32>,
    ack_dirty: bool,
    smoothed_rtt_ms: f64,
    has_rtt_sample: bool,
    last_received_ms: u64,
    idle: bool,
    stalled: bool,
    closed: bool,
    queued: VecDeque<Vec<u8>>,
    outbox: Vec<Vec<u8>>,
}

impl PunchSession {
    /// Keys come from the two ephemeral publics and the sorted endpoint ids.
    pub fn open(config: PunchOpen<'_>) -> Self {
        let shared = x25519(
            config.local_ephemeral_secret,
            config.remote_ephemeral_public,
        );
        let salt = session_salt(config.local_endpoint_id, config.remote_endpoint_id);
        let keys = session_keys(&shared, &salt, config.role == PunchRole::Dialer);
        let chunk_bytes = if config.chunk_bytes == 0 {
            DEFAULT_CHUNK_BYTES
        } else {
            config.chunk_bytes
        };
        let keepalive_ms = if config.keepalive_ms == 0 {
            DEFAULT_KEEPALIVE_MS
        } else {
            config.keepalive_ms
        };
        Self {
            role: config.role,
            connection_id: config.connection_id,
            remote_endpoint_id: config.remote_endpoint_id.to_string(),
            local_ephemeral_public: x25519_public(config.local_ephemeral_secret),
            from_own_punch: config.from_own_punch,
            seal: keys.seal,
            open_key: keys.open,
            chunk_bytes,
            keepalive_ms,
            now_ms: config.now_ms,
            next_ack_ms: config.now_ms.saturating_add(ACK_INTERVAL_MS),
            next_retransmit_ms: config.now_ms.saturating_add(RETRANSMIT_INTERVAL_MS),
            next_keepalive_ms: config.now_ms.saturating_add(keepalive_ms),
            outgoing: 0,
            unacked: BTreeMap::new(),
            expected: 0,
            reorder: BTreeMap::new(),
            incoming: Vec::new(),
            incoming_length: None,
            recent: VecDeque::new(),
            received: HashSet::new(),
            ack_dirty: false,
            smoothed_rtt_ms: 0.0,
            has_rtt_sample: false,
            last_received_ms: config.now_ms,
            idle: false,
            stalled: false,
            closed: false,
            queued: VecDeque::new(),
            outbox: Vec::new(),
        }
    }

    /// Dialer or acceptor.
    pub fn role(&self) -> PunchRole {
        self.role
    }

    /// Packets still waiting for an ack.
    pub fn pending_count(&self) -> usize {
        self.unacked.len()
    }

    /// The session has sent or received a close.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Same thresholds as `MizarNetSession.health`.
    pub fn health(&self) -> PunchHealth {
        let rtt_ms = self.smoothed_rtt_ms.round() as i64;
        if self.closed || self.stalled || self.idle {
            return PunchHealth::Degraded {
                rtt_ms,
                loss_percent: 100,
            };
        }
        if self.unacked.len() > 8 {
            return PunchHealth::Degraded {
                rtt_ms,
                loss_percent: 50,
            };
        }
        if !self.has_rtt_sample {
            return PunchHealth::Unknown;
        }
        PunchHealth::Healthy { rtt_ms }
    }

    /// Chunk, seal, and queue one message. Empty input is one empty chunk.
    pub fn send(&mut self, data: &[u8], now_ms: u64) -> Result<(), SessionClosed> {
        if self.closed {
            return Err(SessionClosed);
        }
        self.now_ms = now_ms;
        if data.is_empty() {
            self.send_chunk(0, &[]);
            return Ok(());
        }
        let mut offset = 0;
        while offset < data.len() {
            let end = (offset + self.chunk_bytes).min(data.len());
            self.send_chunk(data.len(), &data[offset..end]);
            offset = end;
        }
        Ok(())
    }

    /// Next reassembled message, if one is waiting.
    pub fn pop_message(&mut self) -> Option<Vec<u8>> {
        self.queued.pop_front()
    }

    /// Datagrams produced since the last drain, in send order.
    pub fn drain_outbound(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.outbox)
    }

    /// Feed one datagram. Garbage still refreshes the idle timer.
    pub fn receive_datagram(&mut self, data: &[u8], now_ms: u64) {
        if self.closed {
            return;
        }
        self.now_ms = now_ms;
        self.last_received_ms = now_ms;
        self.idle = false;
        let Some(header) = parse_header(data) else {
            return;
        };
        match header.kind {
            PacketType::Data => self.handle_data(data),
            PacketType::Ack => {
                if let Some((_, acks)) = parse_acks(data) {
                    self.process_acks(&acks, now_ms);
                }
            }
            PacketType::Keepalive => {}
            PacketType::Close => {
                let reason = parse_close(data)
                    .map(|(_, reason)| reason)
                    .unwrap_or_default();
                self.close_internal(&format!("the peer closed the session: {reason}"));
            }
            PacketType::ClientHello | PacketType::ServerHello => {}
        }
    }

    /// Run every ack, retransmit, and keepalive deadline that is due.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        while !self.closed {
            let next = self
                .next_ack_ms
                .min(self.next_retransmit_ms)
                .min(self.next_keepalive_ms);
            if next > now_ms {
                break;
            }
            if next == self.next_ack_ms {
                self.flush_acks();
                self.next_ack_ms = self.next_ack_ms.saturating_add(ACK_INTERVAL_MS);
            } else if next == self.next_retransmit_ms {
                self.retransmit(next);
                self.next_retransmit_ms = self
                    .next_retransmit_ms
                    .saturating_add(RETRANSMIT_INTERVAL_MS);
            } else {
                self.outbox.push(keepalive(self.connection_id));
                self.next_keepalive_ms = self.next_keepalive_ms.saturating_add(self.keepalive_ms);
            }
        }
    }

    /// Tell the peer and drop queued messages.
    pub fn close(&mut self) {
        self.close_internal("closed locally");
    }

    fn send_chunk(&mut self, message_length: usize, chunk: &[u8]) {
        let packet_number = self.outgoing;
        self.outgoing = self.outgoing.wrapping_add(1);
        let acks = self.piggybacked_acks();
        let ack_count = acks.len().min(MAX_ACKS);
        let payload_length = 4 + 1 + ack_count * 4 + 4 + chunk.len() + 16;
        let mut authenticated = header(PacketType::Data, self.connection_id, payload_length);
        authenticated.extend_from_slice(&packet_number.to_be_bytes());
        let message = u32::try_from(message_length).unwrap_or(u32::MAX);
        authenticated.extend_from_slice(&message.to_be_bytes());
        let sealed = seal_data(&self.seal, packet_number, &authenticated, chunk);
        let packet = data_packet(
            self.connection_id,
            packet_number,
            &acks,
            message_length,
            &sealed,
        );
        self.outbox.push(packet.clone());
        self.unacked.insert(
            packet_number,
            Pending {
                packet,
                sent_at_ms: self.now_ms,
                attempts: 0,
            },
        );
    }

    fn handle_data(&mut self, data: &[u8]) {
        let Some(packet) = parse_data(data) else {
            return;
        };
        self.process_acks(&packet.acks, self.now_ms);
        let Some(chunk) = open_data(
            &self.open_key,
            packet.packet_number,
            &packet.authenticated,
            &packet.sealed,
        ) else {
            return;
        };
        self.record_received(packet.packet_number);
        if packet.packet_number == self.expected {
            self.accept_chunk(packet.message_length, &chunk);
            self.expected = self.expected.wrapping_add(1);
            while let Some(buffered) = self.reorder.remove(&self.expected) {
                self.accept_chunk(buffered.message_length, &buffered.chunk);
                self.expected = self.expected.wrapping_add(1);
            }
        } else if packet.packet_number > self.expected && self.reorder.len() < REORDER_LIMIT {
            self.reorder.insert(
                packet.packet_number,
                Buffered {
                    message_length: packet.message_length,
                    chunk,
                },
            );
        }
    }

    fn accept_chunk(&mut self, message_length: usize, chunk: &[u8]) {
        if self.incoming_length.is_none() {
            self.incoming_length = Some(message_length);
        }
        self.incoming.extend_from_slice(chunk);
        let Some(total) = self.incoming_length else {
            return;
        };
        if self.incoming.len() < total {
            return;
        }
        let message = self.incoming[..total].to_vec();
        self.incoming.drain(..total);
        self.incoming_length = None;
        self.queued.push_back(message);
    }

    fn record_received(&mut self, packet_number: u32) {
        if !self.received.insert(packet_number) {
            return;
        }
        self.recent.push_back(packet_number);
        if self.recent.len() > RECENT_LIMIT {
            if let Some(dropped) = self.recent.pop_front() {
                self.received.remove(&dropped);
            }
        }
        self.ack_dirty = true;
    }

    fn piggybacked_acks(&self) -> Vec<u32> {
        if !self.ack_dirty {
            return Vec::new();
        }
        let skip = self.recent.len().saturating_sub(MAX_ACKS);
        self.recent.iter().skip(skip).copied().collect()
    }

    fn process_acks(&mut self, acks: &[u32], now_ms: u64) {
        for packet_number in acks {
            let Some(pending) = self.unacked.remove(packet_number) else {
                continue;
            };
            let sample = now_ms.saturating_sub(pending.sent_at_ms) as f64;
            if !self.has_rtt_sample {
                self.smoothed_rtt_ms = sample;
                self.has_rtt_sample = true;
            } else {
                self.smoothed_rtt_ms = 0.875 * self.smoothed_rtt_ms + 0.125 * sample;
            }
        }
    }

    fn flush_acks(&mut self) {
        if self.closed || !self.ack_dirty {
            return;
        }
        self.ack_dirty = false;
        let skip = self.recent.len().saturating_sub(MAX_ACKS);
        let acks: Vec<u32> = self.recent.iter().skip(skip).copied().collect();
        self.outbox.push(ack_packet(self.connection_id, &acks));
    }

    fn retransmit(&mut self, now_ms: u64) {
        if self.closed {
            return;
        }
        if now_ms.saturating_sub(self.last_received_ms) > IDLE_AFTER_MS {
            self.idle = true;
        }
        if self.unacked.len() > UNACKED_CAPACITY {
            self.stalled = true;
        }
        let due: Vec<u32> = self
            .unacked
            .iter()
            .filter(|(_, pending)| {
                now_ms.saturating_sub(pending.sent_at_ms) > rto_ms(pending.attempts)
            })
            .map(|(number, _)| *number)
            .collect();
        for number in due {
            let Some(pending) = self.unacked.get(&number).cloned() else {
                continue;
            };
            if pending.attempts >= MAX_ATTEMPTS {
                self.stalled = true;
                continue;
            }
            self.outbox.push(pending.packet.clone());
            self.unacked.insert(
                number,
                Pending {
                    packet: pending.packet,
                    sent_at_ms: now_ms,
                    attempts: pending.attempts + 1,
                },
            );
        }
    }

    fn close_internal(&mut self, reason: &str) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.outbox.push(close_packet(self.connection_id, reason));
        self.queued.clear();
    }
}

/// A hello packet signed by `identity`. The signed bytes are the handshake message.
pub fn signed_hello(
    identity: &Identity,
    kind: PacketType,
    connection_id: u64,
    ephemeral_public: &[u8; 32],
) -> Vec<u8> {
    let message = handshake_message(kind, connection_id, ephemeral_public, &identity.endpoint_id);
    let signature = identity.sign(&message);
    hello(
        kind,
        connection_id,
        &identity.endpoint_id,
        ephemeral_public,
        &signature,
    )
}

/// Parse a hello and check its signature. A bad signature is `None`.
pub fn verified_hello(packet: &[u8]) -> Option<VerifiedHello> {
    let (header, handshake) = parse_hello(packet)?;
    let message = handshake_message(
        header.kind,
        header.connection_id,
        &handshake.ephemeral_public_key,
        &handshake.endpoint_id,
    );
    if !Identity::verify(&handshake.endpoint_id, &message, &handshake.signature) {
        return None;
    }
    let ephemeral_public = <[u8; 32]>::try_from(handshake.ephemeral_public_key).ok()?;
    Some(VerifiedHello {
        connection_id: header.connection_id,
        kind: header.kind,
        endpoint_id: handshake.endpoint_id,
        ephemeral_public,
    })
}

fn rto_ms(attempts: u32) -> u64 {
    if attempts == 0 {
        return 300;
    }
    let shifted = 300u64 << attempts.min(4);
    shifted.min(2_000)
}
