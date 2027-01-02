//! Bounded events for the shell.
//!
//! Snapshots of one domain collapse to the latest frame, and a domain emits
//! at most once per 33 ms (30 Hz, whole milliseconds). Approvals, questions,
//! and platform requests are edge-triggered: a full queue drops a snapshot
//! to keep them. `dropped_snapshots` counts frames that never reached the
//! shell.

use std::collections::VecDeque;

/// 30 Hz, truncated to a whole millisecond. Faster than this is coalesced.
pub const SNAPSHOT_INTERVAL_MS: u64 = 33;

/// Queued events. Edge events may sit past this when no snapshot can be dropped.
pub const MAILBOX_CAPACITY: usize = 256;

/// Which snapshot a frame carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnapshotDomain {
    /// Connection and path.
    Link,
    /// The session list.
    SessionList,
    /// Live narrative for one session.
    Narrative,
    /// The composer draft.
    Composer,
    /// Account and pairing.
    Account,
}

/// One domain's latest published revision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DomainSnapshot {
    /// Which block of UI this is.
    pub domain: SnapshotDomain,
    /// Monotonic for that domain. The shell skips an unchanged revision.
    pub revision: u64,
}

/// What the shell receives. Edge variants are never coalesced.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CoreEvent {
    /// A domain snapshot. An older queued frame of the same domain is replaced.
    Snapshot(DomainSnapshot),
    /// An approval the user has to answer. Not dropped.
    Approval { id: String },
    /// A question the user has to answer. Not dropped.
    Question { id: String },
    /// Work only the shell can do. Not dropped.
    PlatformRequest { id: String },
}

#[derive(Clone, Debug)]
struct Held {
    snapshot: DomainSnapshot,
    ready_ms: u64,
}

/// The queue between the runtime and the shell.
pub struct Mailbox {
    queue: VecDeque<CoreEvent>,
    held: Vec<Held>,
    last_emit_ms: [Option<u64>; 5],
    dropped_snapshots: u64,
}

impl Mailbox {
    /// Empty mailbox. The first snapshot of a domain may emit immediately.
    pub fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            held: Vec::new(),
            last_emit_ms: [None; 5],
            dropped_snapshots: 0,
        }
    }

    /// Snapshots replaced or discarded before the shell saw them.
    pub fn dropped_snapshots(&self) -> u64 {
        self.dropped_snapshots
    }

    /// How many events are waiting, not counting a snapshot still inside the interval.
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    /// No queued events. A held snapshot does not count.
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// Publish a snapshot at `now_ms`.
    pub fn push_snapshot(&mut self, now_ms: u64, snapshot: DomainSnapshot) {
        if self.replace_queued(snapshot) || self.replace_held(snapshot) {
            return;
        }
        if let Some(last) = self.last_emit_ms[domain_index(snapshot.domain)] {
            let ready_ms = last.saturating_add(SNAPSHOT_INTERVAL_MS);
            if now_ms < ready_ms {
                self.held.push(Held { snapshot, ready_ms });
                return;
            }
        }
        self.enqueue_snapshot(now_ms, snapshot);
    }

    /// Queue an edge event. A queued snapshot is dropped first if the mailbox is full.
    pub fn push_approval(&mut self, id: impl Into<String>) {
        self.push_edge(CoreEvent::Approval { id: id.into() });
    }

    /// Queue a question. Same retention rule as an approval.
    pub fn push_question(&mut self, id: impl Into<String>) {
        self.push_edge(CoreEvent::Question { id: id.into() });
    }

    /// Queue a platform request. Same retention rule as an approval.
    pub fn push_platform_request(&mut self, id: impl Into<String>) {
        self.push_edge(CoreEvent::PlatformRequest { id: id.into() });
    }

    /// Release snapshots whose interval has elapsed.
    pub fn poll(&mut self, now_ms: u64) {
        let ready = self
            .held
            .extract_if(.., |held| now_ms >= held.ready_ms)
            .map(|held| held.snapshot)
            .collect::<Vec<_>>();
        for snapshot in ready {
            self.enqueue_snapshot(now_ms, snapshot);
        }
    }

    /// Next event, if the shell has one waiting.
    pub fn pop(&mut self) -> Option<CoreEvent> {
        self.queue.pop_front()
    }

    fn push_edge(&mut self, event: CoreEvent) {
        if self.queue.len() >= MAILBOX_CAPACITY {
            self.drop_oldest_snapshot();
        }
        self.queue.push_back(event);
    }

    fn enqueue_snapshot(&mut self, now_ms: u64, snapshot: DomainSnapshot) {
        if self.queue.len() >= MAILBOX_CAPACITY && !self.drop_oldest_snapshot() {
            self.dropped_snapshots = self.dropped_snapshots.saturating_add(1);
            return;
        }
        let domain = snapshot.domain;
        self.queue.push_back(CoreEvent::Snapshot(snapshot));
        self.last_emit_ms[domain_index(domain)] = Some(now_ms);
    }

    fn replace_queued(&mut self, snapshot: DomainSnapshot) -> bool {
        for event in &mut self.queue {
            if let CoreEvent::Snapshot(existing) = event {
                if existing.domain == snapshot.domain {
                    *existing = snapshot;
                    self.dropped_snapshots = self.dropped_snapshots.saturating_add(1);
                    return true;
                }
            }
        }
        false
    }

    fn replace_held(&mut self, snapshot: DomainSnapshot) -> bool {
        for held in &mut self.held {
            if held.snapshot.domain == snapshot.domain {
                held.snapshot = snapshot;
                self.dropped_snapshots = self.dropped_snapshots.saturating_add(1);
                return true;
            }
        }
        false
    }

    fn drop_oldest_snapshot(&mut self) -> bool {
        let Some(index) = self
            .queue
            .iter()
            .position(|event| matches!(event, CoreEvent::Snapshot(_)))
        else {
            return false;
        };
        self.queue.remove(index);
        self.dropped_snapshots = self.dropped_snapshots.saturating_add(1);
        true
    }
}

impl Default for Mailbox {
    fn default() -> Self {
        Self::new()
    }
}

fn domain_index(domain: SnapshotDomain) -> usize {
    match domain {
        SnapshotDomain::Link => 0,
        SnapshotDomain::SessionList => 1,
        SnapshotDomain::Narrative => 2,
        SnapshotDomain::Composer => 3,
        SnapshotDomain::Account => 4,
    }
}
