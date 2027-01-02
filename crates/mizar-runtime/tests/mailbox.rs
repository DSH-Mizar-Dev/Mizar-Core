//! Snapshot coalescing and edge-event retention.

use mizar_runtime::{
    CoreEvent, DomainSnapshot, Mailbox, SnapshotDomain, MAILBOX_CAPACITY, SNAPSHOT_INTERVAL_MS,
};

fn narrative(revision: u64) -> DomainSnapshot {
    DomainSnapshot {
        domain: SnapshotDomain::Narrative,
        revision,
    }
}

#[test]
fn a_queued_snapshot_is_replaced_by_the_later_revision() {
    let mut mailbox = Mailbox::new();
    mailbox.push_snapshot(0, narrative(1));
    mailbox.push_snapshot(1, narrative(2));
    assert_eq!(mailbox.dropped_snapshots(), 1);
    assert_eq!(mailbox.len(), 1);
    assert_eq!(mailbox.pop(), Some(CoreEvent::Snapshot(narrative(2))));
}

#[test]
fn a_delivered_domain_waits_out_the_interval() {
    let mut mailbox = Mailbox::new();
    mailbox.push_snapshot(0, narrative(1));
    assert!(mailbox.pop().is_some());
    mailbox.push_snapshot(10, narrative(2));
    mailbox.push_snapshot(20, narrative(3));
    assert_eq!(mailbox.dropped_snapshots(), 1);
    assert!(mailbox.is_empty());
    mailbox.poll(SNAPSHOT_INTERVAL_MS - 1);
    assert!(mailbox.is_empty());
    mailbox.poll(SNAPSHOT_INTERVAL_MS);
    assert_eq!(mailbox.pop(), Some(CoreEvent::Snapshot(narrative(3))));
}

#[test]
fn two_domains_both_emit() {
    let mut mailbox = Mailbox::new();
    mailbox.push_snapshot(
        0,
        DomainSnapshot {
            domain: SnapshotDomain::Link,
            revision: 4,
        },
    );
    mailbox.push_snapshot(0, narrative(5));
    assert_eq!(mailbox.len(), 2);
    assert_eq!(mailbox.dropped_snapshots(), 0);
}

#[test]
fn an_approval_evicts_a_snapshot_when_the_mailbox_is_full() {
    let mut mailbox = Mailbox::new();
    for index in 0..MAILBOX_CAPACITY - 1 {
        mailbox.push_approval(format!("a{index}"));
    }
    mailbox.push_snapshot(0, narrative(1));
    assert_eq!(mailbox.len(), MAILBOX_CAPACITY);
    mailbox.push_question("q");
    assert_eq!(mailbox.dropped_snapshots(), 1);
    assert!(mailbox
        .pop()
        .is_some_and(|event| matches!(event, CoreEvent::Approval { .. })));
    let mut saw_question = false;
    let mut saw_snapshot = false;
    while let Some(event) = mailbox.pop() {
        match event {
            CoreEvent::Question { id } => {
                assert_eq!(id, "q");
                saw_question = true;
            }
            CoreEvent::Snapshot(_) => saw_snapshot = true,
            _ => {}
        }
    }
    assert!(saw_question);
    assert!(!saw_snapshot);
}

#[test]
fn edge_events_stay_when_nothing_else_can_be_dropped() {
    let mut mailbox = Mailbox::new();
    for index in 0..MAILBOX_CAPACITY {
        mailbox.push_approval(format!("a{index}"));
    }
    mailbox.push_platform_request("keychain");
    mailbox.push_snapshot(0, narrative(9));
    assert_eq!(mailbox.dropped_snapshots(), 1);
    assert_eq!(mailbox.len(), MAILBOX_CAPACITY + 1);
    let mut requests = 0;
    while let Some(event) = mailbox.pop() {
        if matches!(event, CoreEvent::PlatformRequest { .. }) {
            requests += 1;
        }
    }
    assert_eq!(requests, 1);
}
