//! `HistorySyncPolicyTests`, the revision cases, and seq-precision repair.

use mizar_session::{
    history_is_current, needs_seq_precision_repair, CachedHistory, MessagesCursor,
    SEQ_PRECISION_LIMIT,
};

fn page(
    synced: Option<i64>,
    revision: Option<&str>,
    delivered_seq: Option<i64>,
    fixed: Option<bool>,
) -> CachedHistory {
    CachedHistory {
        synced_updated_at: synced,
        content_revision: revision.map(str::to_string),
        delivered_seq,
        seq_precision_fixed: fixed,
    }
}

#[test]
fn seq_precision_limit_is_two_to_the_fifty_three() {
    assert_eq!(SEQ_PRECISION_LIMIT, 1_i64 << 53);
    assert_eq!(SEQ_PRECISION_LIMIT, 9_007_199_254_740_992);
}

#[test]
fn no_cache_is_not_current() {
    assert!(!history_is_current(None, 10, None));
}

#[test]
fn pre_upgrade_cache_is_not_current() {
    let cached = page(None, None, None, None);
    assert!(!history_is_current(Some(&cached), 10, None));
}

#[test]
fn behind_is_not_current() {
    let cached = page(Some(9), None, None, None);
    assert!(!history_is_current(Some(&cached), 10, None));
}

#[test]
fn equal_covers() {
    let cached = page(Some(10), None, None, None);
    assert!(history_is_current(Some(&cached), 10, None));
}

#[test]
fn ahead_covers() {
    let cached = page(Some(11), None, None, None);
    assert!(history_is_current(Some(&cached), 10, None));
}

#[test]
fn history_revision_is_exact_only_when_the_row_supplies_one() {
    let prudent = page(Some(10), Some("rev-a"), None, None);
    assert!(history_is_current(Some(&prudent), 10, None));
    assert!(history_is_current(Some(&prudent), 10, Some("rev-a")));
    assert!(!history_is_current(Some(&prudent), 10, Some("rev-b")));
    assert!(history_is_current(Some(&prudent), 10, Some("  ")));
    assert!(!history_is_current(Some(&prudent), 11, Some("rev-a")));
    assert!(!history_is_current(Some(&prudent), 11, Some("  ")));
    assert!(!history_is_current(Some(&prudent), 10, Some(" rev-a ")));

    let unproven = page(Some(10), None, None, None);
    assert!(!history_is_current(Some(&unproven), 10, Some("rev-a")));
    assert!(history_is_current(Some(&unproven), 10, Some("")));
}

#[test]
fn seq_above_the_limit_needs_one_repair() {
    let rounded = 1_798_016_797_914_000_128;
    assert!(rounded > SEQ_PRECISION_LIMIT);
    assert!(needs_seq_precision_repair(Some(rounded), None));
    assert!(!needs_seq_precision_repair(Some(rounded), Some(true)));
    assert!(needs_seq_precision_repair(Some(rounded), Some(false)));

    assert!(!needs_seq_precision_repair(Some(SEQ_PRECISION_LIMIT), None));
    assert!(needs_seq_precision_repair(
        Some(SEQ_PRECISION_LIMIT + 1),
        None
    ));
    assert!(!needs_seq_precision_repair(
        Some(SEQ_PRECISION_LIMIT + 1),
        Some(true)
    ));
    assert!(!needs_seq_precision_repair(Some(42), None));
    assert!(!needs_seq_precision_repair(None, None));

    let broken = page(None, None, Some(rounded), None);
    assert!(broken.needs_seq_precision_repair());
    let marked = page(None, None, Some(rounded), Some(true));
    assert!(!marked.needs_seq_precision_repair());
}

#[test]
fn repaired_seq_asks_for_one_full_page() {
    let rounded = 1_798_016_797_914_000_128;
    let broken = page(None, None, Some(rounded), None);
    assert_eq!(
        MessagesCursor::resolving(Some(&broken)),
        MessagesCursor::Empty
    );

    let marked = page(None, None, Some(rounded), Some(true));
    assert_eq!(
        MessagesCursor::resolving(Some(&marked)),
        MessagesCursor::After(rounded)
    );

    let on_the_line = page(None, None, Some(SEQ_PRECISION_LIMIT), None);
    assert_eq!(
        MessagesCursor::resolving(Some(&on_the_line)),
        MessagesCursor::After(SEQ_PRECISION_LIMIT)
    );

    let just_over = page(None, None, Some(SEQ_PRECISION_LIMIT + 1), None);
    assert_eq!(
        MessagesCursor::resolving(Some(&just_over)),
        MessagesCursor::Empty
    );

    let small = page(None, None, Some(42), None);
    assert_eq!(
        MessagesCursor::resolving(Some(&small)),
        MessagesCursor::After(42)
    );
    assert_eq!(MessagesCursor::resolving(None), MessagesCursor::Empty);

    let unstated = page(None, None, None, None);
    assert_eq!(
        MessagesCursor::resolving(Some(&unstated)),
        MessagesCursor::Unstated
    );

    assert!(MessagesCursor::After(42).is_delta());
    assert!(!MessagesCursor::Empty.is_delta());
    assert!(!MessagesCursor::Unstated.is_delta());
}
