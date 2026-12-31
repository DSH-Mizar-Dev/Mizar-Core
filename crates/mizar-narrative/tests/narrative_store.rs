//! Ports of the narrative state rules that live in `AppModel` on iOS.

use std::collections::BTreeMap;

use mizar_narrative::{
    dropping_oldest_local_pending, is_local_pending, parse_json, restoring_uncovered_locals,
    ConversationTurn, DelegationProvenance, JsonValue, NarrativeAnswerEvent, NarrativePhase,
    NarrativeState, NarrativeStore, NarrativeUpdateEvent, SessionNarrativeSnapshot,
    TurnNarrativeSegment, OPTIMISTIC_FOCUS,
};

fn segment(
    id: &str,
    phase: NarrativePhase,
    anchor: Option<i64>,
    started_at: i64,
    focus: &str,
) -> TurnNarrativeSegment {
    TurnNarrativeSegment {
        segment_id: id.to_string(),
        turn: None,
        anchor_seq: anchor,
        phase,
        phase_label: None,
        focus: focus.to_string(),
        summary: None,
        started_at,
        ended_at: None,
        thinking: None,
        items: Vec::new(),
    }
}

fn provenance(id: &str, title: &str) -> DelegationProvenance {
    DelegationProvenance {
        delegation_id: id.to_string(),
        route: "local".to_string(),
        caller_host_id: "host-1".to_string(),
        caller_host_name: "Phone".to_string(),
        caller_engine: "local".to_string(),
        caller_session_id: "caller-session".to_string(),
        caller_title: Some(title.to_string()),
        prompt_preview: None,
    }
}

fn tagged(kind: &str, payload: JsonValue) -> String {
    let mut object = BTreeMap::new();
    object.insert("kind".to_string(), JsonValue::String(kind.to_string()));
    object.insert("event".to_string(), payload);
    JsonValue::Object(object).to_json()
}

fn update_event_json(
    session_id: &str,
    revision: i64,
    segment: TurnNarrativeSegment,
    provenance: Option<DelegationProvenance>,
) -> String {
    tagged(
        "update",
        NarrativeUpdateEvent {
            session_id: session_id.to_string(),
            revision,
            segment,
            provenance,
        }
        .to_value(),
    )
}

fn answer_event_json(
    session_id: &str,
    segment_id: &str,
    delta: &str,
    full: bool,
    final_flag: bool,
) -> String {
    tagged(
        "answer",
        NarrativeAnswerEvent {
            session_id: session_id.to_string(),
            segment_id: segment_id.to_string(),
            turn: None,
            delta: delta.to_string(),
            full,
            r#final: final_flag,
        }
        .to_value(),
    )
}

fn snapshot_event_json(
    session_id: &str,
    revision: i64,
    segments: Vec<TurnNarrativeSegment>,
    active_answer: Option<NarrativeAnswerEvent>,
    provenance: Option<DelegationProvenance>,
) -> String {
    tagged(
        "snapshot",
        SessionNarrativeSnapshot {
            session_id: session_id.to_string(),
            revision,
            segments,
            active_answer,
            provenance,
        }
        .to_value(),
    )
}

fn absorb(store: &NarrativeStore, event_json: &str) -> (bool, bool, NarrativeState) {
    let raw = store.absorb_json(event_json).expect("absorb event");
    let value = parse_json(&raw).expect("result json");
    let refresh = value
        .get("refreshConversation")
        .and_then(JsonValue::as_bool)
        .expect("refreshConversation flag");
    let changed = value
        .get("changed")
        .and_then(JsonValue::as_bool)
        .expect("changed flag");
    let state = NarrativeState::from_value(value.get("state").expect("state")).expect("state");
    (refresh, changed, state)
}

fn cache_json(
    segments: Vec<TurnNarrativeSegment>,
    provenance: Option<DelegationProvenance>,
) -> String {
    let mut object = BTreeMap::new();
    object.insert(
        "narratives".to_string(),
        JsonValue::Array(
            segments
                .iter()
                .map(TurnNarrativeSegment::to_value)
                .collect(),
        ),
    );
    object.insert(
        "provenance".to_string(),
        provenance
            .as_ref()
            .map(DelegationProvenance::to_value)
            .unwrap_or(JsonValue::Null),
    );
    JsonValue::Object(object).to_json()
}

fn segment_ids(segments: &[TurnNarrativeSegment]) -> Vec<&str> {
    segments
        .iter()
        .map(|segment| segment.segment_id.as_str())
        .collect()
}

fn ids(state: &NarrativeState) -> Vec<&str> {
    segment_ids(&state.segments)
}

#[test]
fn empty_store_and_unknown_session() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<NarrativeStore>();

    let store = NarrativeStore::new();
    assert!(store.is_empty());
    assert_eq!(store.len(), 0);

    let state = store.state("missing");
    assert_eq!(state.session_id, "missing");
    assert_eq!(state.revision, 0);
    assert!(state.segments.is_empty());
    assert!(state.answers.is_empty());
    assert!(state.provenance.is_none());
    // Reading an unknown session does not insert an entry.
    assert_eq!(store.len(), 0);

    let parsed = NarrativeState::from_json(&store.state_json("missing")).unwrap();
    assert_eq!(parsed, state);
    assert!(store.live_focus("missing").is_none());
    assert!(store.provenance("missing").is_none());
    assert_eq!(store.provenance_json("missing"), "null");
    assert!(!store.is_live("missing", None, None));
    assert!(!store.is_live("missing", None, Some(true)));

    store.clear();
    store.reset();
    assert!(store.is_empty());
}

#[test]
fn prime_empty_memory_loads_cached_ordered_segments_and_provenance() {
    let store = NarrativeStore::new();
    let cached_segments = vec![
        segment("s20", NarrativePhase::Completed, Some(20), 20, "twenty"),
        segment("u-b", NarrativePhase::Completed, None, 30, "unanchored b"),
        segment("s10", NarrativePhase::Completed, Some(10), 10, "ten"),
        segment("u-a", NarrativePhase::Completed, None, 40, "unanchored a"),
    ];
    let cached_provenance = provenance("d1", "Parent session");
    let cached = cache_json(cached_segments, Some(cached_provenance.clone()));

    let primed = NarrativeState::from_json(&store.prime_json("s", &cached).unwrap()).unwrap();
    assert_eq!(primed.session_id, "s");
    assert_eq!(primed.revision, 0);
    assert!(primed.answers.is_empty());
    assert_eq!(ids(&primed), ["s10", "s20", "u-a", "u-b"]);
    assert_eq!(primed.provenance, Some(cached_provenance.clone()));
    assert_eq!(store.state("s"), primed);
    assert_eq!(store.provenance("s"), Some(cached_provenance.clone()));
    assert_eq!(
        DelegationProvenance::from_json(&store.provenance_json("s")).unwrap(),
        cached_provenance
    );

    // An array cache shape carries segments and no provenance.
    let array_cache = JsonValue::Array(vec![
        segment("late", NarrativePhase::Running, Some(9), 90, "late").to_value(),
        segment("early", NarrativePhase::Running, Some(2), 20, "early").to_value(),
    ])
    .to_json();
    let array_state =
        NarrativeState::from_json(&store.prime_json("arr", &array_cache).unwrap()).unwrap();
    assert_eq!(ids(&array_state), ["early", "late"]);
    assert!(array_state.provenance.is_none());

    // A state-shaped cache object uses the `segments` key.
    let state_cache = format!(
        r#"{{"segments":[{}],"provenance":null}}"#,
        segment("only", NarrativePhase::Running, Some(1), 1, "only")
            .to_value()
            .to_json()
    );
    let state_primed =
        NarrativeState::from_json(&store.prime_json("seg", &state_cache).unwrap()).unwrap();
    assert_eq!(ids(&state_primed), ["only"]);
    assert!(state_primed.provenance.is_none());

    // A null cache leaves an empty memory state empty.
    let empty = NarrativeState::from_json(&store.prime_json("nil", "null").unwrap()).unwrap();
    assert!(empty.segments.is_empty());
    assert!(empty.provenance.is_none());
    assert!(store.live_focus("nil").is_none());
}

#[test]
fn prime_empty_memory_takes_cached_provenance_even_when_memory_has_none() {
    let store = NarrativeStore::new();
    let old = provenance("old", "Old");
    let new = provenance("new", "New");
    let (_, _, state) = absorb(
        &store,
        &snapshot_event_json("s", 0, Vec::new(), None, Some(old.clone())),
    );
    assert_eq!(state.provenance, Some(old));

    let cached = cache_json(Vec::new(), Some(new.clone()));
    let primed = NarrativeState::from_json(&store.prime_json("s", &cached).unwrap()).unwrap();
    assert_eq!(primed.provenance, Some(new));

    // Memory is still "empty" by the revision/segments/answers rule, so a null
    // cache clears provenance exactly like the Swift branch assigns nil.
    let cleared = NarrativeState::from_json(&store.prime_json("s", "null").unwrap()).unwrap();
    assert!(cleared.provenance.is_none());
}

#[test]
fn prime_non_empty_memory_unions_and_keeps_memory_values() {
    let store = NarrativeStore::new();
    let memory_provenance = provenance("memory", "Memory parent");
    let cached_provenance = provenance("cached", "Cached parent");
    let mut shared_memory = segment(
        "shared",
        NarrativePhase::Running,
        Some(5),
        50,
        "memory wins",
    );
    shared_memory.turn = Some(2);
    absorb(
        &store,
        &update_event_json("s", 2, shared_memory, Some(memory_provenance.clone())),
    );
    absorb(
        &store,
        &answer_event_json("s", "shared", "answer body", false, false),
    );

    let cached = cache_json(
        vec![
            segment(
                "shared",
                NarrativePhase::Completed,
                Some(5),
                40,
                "cached old",
            ),
            segment(
                "cached-only",
                NarrativePhase::Completed,
                Some(1),
                10,
                "old row",
            ),
        ],
        Some(cached_provenance.clone()),
    );
    let primed = NarrativeState::from_json(&store.prime_json("s", &cached).unwrap()).unwrap();
    assert_eq!(primed.revision, 2);
    assert_eq!(ids(&primed), ["cached-only", "shared"]);
    let shared = primed
        .segments
        .iter()
        .find(|segment| segment.segment_id == "shared")
        .unwrap();
    assert_eq!(shared.focus, "memory wins");
    assert_eq!(shared.phase, NarrativePhase::Running);
    assert_eq!(shared.turn, Some(2));
    assert_eq!(primed.answers["shared"].text, "answer body");
    // Memory provenance is kept; cached provenance only fills a missing field.
    assert_eq!(primed.provenance, Some(memory_provenance));

    // Answers alone make memory non-empty, so the cached rows are unioned in
    // and the missing memory provenance is filled from the cache.
    absorb(
        &store,
        &answer_event_json("fill", "other", "partial", false, false),
    );
    let filled_cache = cache_json(
        vec![segment(
            "cached-row",
            NarrativePhase::Completed,
            Some(3),
            30,
            "row",
        )],
        Some(cached_provenance.clone()),
    );
    let filled =
        NarrativeState::from_json(&store.prime_json("fill", &filled_cache).unwrap()).unwrap();
    assert_eq!(ids(&filled), ["cached-row"]);
    assert_eq!(filled.revision, 0);
    assert_eq!(filled.answers["other"].text, "partial");
    assert_eq!(filled.provenance, Some(cached_provenance));
}

#[test]
fn begin_optimistic_segment_shape_and_ordering() {
    let store = NarrativeStore::new();
    let state = store.begin_optimistic("s", 1_700_000_005_000, "1234-ABCD");
    assert_eq!(store.state("s"), state);
    assert_eq!(state.segments.len(), 1);
    let optimistic = &state.segments[0];
    assert_eq!(
        optimistic.segment_id,
        "local-pending-0001700000005000-1234-ABCD"
    );
    let digits = optimistic
        .segment_id
        .strip_prefix("local-pending-")
        .and_then(|rest| rest.split('-').next())
        .unwrap();
    assert_eq!(digits.len(), 16);
    assert_eq!(digits, "0001700000005000");
    assert_eq!(optimistic.phase, NarrativePhase::Starting);
    assert_eq!(optimistic.focus, "Understanding your request…");
    assert_eq!(optimistic.focus, OPTIMISTIC_FOCUS);
    assert_eq!(optimistic.focus.chars().last(), Some('\u{2026}'));
    assert_eq!(optimistic.started_at, 1_700_000_005_000);
    assert!(optimistic.turn.is_none());
    assert!(optimistic.anchor_seq.is_none());
    assert!(optimistic.summary.is_none());
    assert!(optimistic.ended_at.is_none());
    assert!(optimistic.thinking.is_none());
    assert!(optimistic.items.is_empty());
    assert!(optimistic.is_live());
    assert_eq!(
        store.live_focus("s").as_deref(),
        Some("Understanding your request…")
    );
    assert!(is_local_pending(optimistic));

    let second = store.begin_optimistic("s", 1_700_000_006_000, "second");
    assert_eq!(second.segments.len(), 2);
    assert_eq!(
        ids(&second),
        [
            "local-pending-0001700000005000-1234-ABCD",
            "local-pending-0001700000006000-second"
        ]
    );

    // Unanchored optimistic rows sort after every anchored row.
    absorb(
        &store,
        &update_event_json(
            "anchored",
            1,
            segment("anchored", NarrativePhase::Completed, Some(10), 10, "done"),
            None,
        ),
    );
    let anchored = store.begin_optimistic("anchored", 1, "tok");
    assert_eq!(
        ids(&anchored),
        ["anchored", "local-pending-0000000000000001-tok"]
    );
    let json_state =
        NarrativeState::from_json(&store.begin_optimistic_json("json", 42, "tok")).unwrap();
    assert_eq!(ids(&json_state), ["local-pending-0000000000000042-tok"]);

    // Empty session id is ignored and does not create a map entry.
    let before_len = store.len();
    let ignored = store.begin_optimistic("", 1, "tok");
    assert!(ignored.segments.is_empty());
    assert_eq!(store.len(), before_len);
    assert!(store.live_focus("").is_none());
}

#[test]
fn absorb_update_refresh_and_stale_revision_filtering() {
    let store = NarrativeStore::new();
    let session = "desktop";

    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            session,
            1,
            segment("live", NarrativePhase::Running, Some(10), 1, "first"),
            None,
        ),
    );
    assert!(refresh);
    assert!(changed);
    assert_eq!(state.revision, 1);
    assert_eq!(ids(&state), ["live"]);

    // Still live: a focus change is not a new turn and not a settle.
    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            session,
            2,
            segment("live", NarrativePhase::Running, Some(10), 1, "第二"),
            None,
        ),
    );
    assert!(!refresh);
    assert!(changed);
    assert_eq!(state.revision, 2);
    assert_eq!(state.segments[0].focus, "第二");

    // A live row settling triggers a conversation reload.
    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            session,
            3,
            segment("live", NarrativePhase::Completed, Some(10), 1, "done"),
            None,
        ),
    );
    assert!(refresh);
    assert!(changed);
    assert_eq!(state.revision, 3);
    assert!(!state.segments[0].is_live());

    // An answer final triggers a reload; a non-final fragment does not.
    let (refresh, changed, state) = absorb(
        &store,
        &answer_event_json(session, "live", "x", false, false),
    );
    assert!(!refresh);
    assert!(changed);
    assert_eq!(state.answers["live"].text, "x");
    assert!(!state.answers["live"].r#final);
    let (refresh, changed, state) = absorb(
        &store,
        &answer_event_json(session, "live", "y", false, true),
    );
    assert!(refresh);
    assert!(changed);
    assert_eq!(state.answers["live"].text, "xy");
    assert!(state.answers["live"].r#final);

    // A stale revision for a new id is rejected by the reducer and does not
    // count as a new segment or change state.
    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            session,
            1,
            segment("stale", NarrativePhase::Running, Some(20), 1, "stale"),
            None,
        ),
    );
    assert!(!refresh);
    assert!(!changed);
    assert_eq!(state.revision, 3);
    assert_eq!(ids(&state), ["live"]);

    // A snapshot never refreshes the conversation itself.
    let (refresh, changed, state) = absorb(
        &store,
        &snapshot_event_json(
            session,
            4,
            vec![segment("snap", NarrativePhase::Running, None, 1, "snap")],
            None,
            None,
        ),
    );
    assert!(!refresh);
    assert!(changed);
    assert_eq!(state.revision, 4);
    assert_eq!(ids(&state), ["snap"]);

    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            session,
            5,
            segment("settled-new", NarrativePhase::Completed, None, 1, "new"),
            None,
        ),
    );
    assert!(refresh);
    assert!(changed);
    assert_eq!(state.revision, 5);
    assert_eq!(ids(&state), ["settled-new", "snap"]);

    // A stale update naming an existing live row as completed is filtered by
    // revisionOK even though `applied` sees the id in the reduced state.
    let store = NarrativeStore::new();
    absorb(
        &store,
        &update_event_json(
            "s",
            5,
            segment("row", NarrativePhase::Running, Some(1), 1, "live"),
            None,
        ),
    );
    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            "s",
            4,
            segment("row", NarrativePhase::Completed, Some(1), 1, "stale done"),
            None,
        ),
    );
    assert!(!refresh);
    assert!(!changed);
    assert_eq!(state.revision, 5);
    assert_eq!(state.segments[0].phase, NarrativePhase::Running);
    assert_eq!(state.segments[0].focus, "live");

    // Equal revision is accepted (`>=`), and a brand-new segment still refreshes.
    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            "s",
            5,
            segment("equal", NarrativePhase::Completed, Some(2), 2, "equal rev"),
            None,
        ),
    );
    assert!(refresh);
    assert!(changed);
    assert_eq!(state.revision, 5);
    assert_eq!(ids(&state), ["row", "equal"]);
}

#[test]
fn absorb_update_drops_oldest_local_pending_only_for_new_applied_segment() {
    let store = NarrativeStore::new();
    store.begin_optimistic("s", 100, "a");
    store.begin_optimistic("s", 200, "b");
    let local_a = "local-pending-0000000000000100-a";
    let local_b = "local-pending-0000000000000200-b";

    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            "s",
            1,
            segment(
                "server-1",
                NarrativePhase::Running,
                Some(10),
                300,
                "server 1",
            ),
            None,
        ),
    );
    assert!(refresh);
    assert!(changed);
    assert_eq!(ids(&state), ["server-1", local_b]);
    assert!(!state
        .segments
        .iter()
        .any(|segment| segment.segment_id == local_a));

    // Updating an existing segment is not a brand-new segment: it keeps the
    // remaining local placeholder.
    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            "s",
            2,
            segment("server-1", NarrativePhase::Completed, Some(10), 300, "done"),
            None,
        ),
    );
    assert!(refresh);
    assert!(changed);
    assert_eq!(ids(&state), ["server-1", local_b]);

    store.begin_optimistic("s", 400, "c");
    let local_c = "local-pending-0000000000000400-c";
    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            "s",
            3,
            segment(
                "server-2",
                NarrativePhase::Running,
                Some(20),
                500,
                "server 2",
            ),
            None,
        ),
    );
    assert!(refresh);
    assert!(changed);
    assert_eq!(ids(&state), ["server-1", "server-2", local_c]);

    // A stale new id is not applied and does not drop the local row.
    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            "s",
            1,
            segment("stale", NarrativePhase::Running, Some(30), 600, "stale"),
            None,
        ),
    );
    assert!(!refresh);
    assert!(!changed);
    assert_eq!(ids(&state), ["server-1", "server-2", local_c]);

    // Updating an existing live row (still live) keeps the local row and does
    // not refresh the conversation.
    let (refresh, changed, state) = absorb(
        &store,
        &update_event_json(
            "s",
            4,
            segment(
                "server-2",
                NarrativePhase::Running,
                Some(20),
                500,
                "updated",
            ),
            None,
        ),
    );
    assert!(!refresh);
    assert!(changed);
    assert_eq!(ids(&state), ["server-1", "server-2", local_c]);
    assert_eq!(state.revision, 4);
}

#[test]
fn absorb_snapshot_restores_uncovered_locals_with_1500ms_slack() {
    // Exactly on the slack boundary: server.startedAt + 1500 == local.startedAt
    // covers the placeholder.
    let store = NarrativeStore::new();
    store.begin_optimistic("covered", 5_000, "x");
    let (refresh, changed, state) = absorb(
        &store,
        &snapshot_event_json(
            "covered",
            1,
            vec![segment(
                "server",
                NarrativePhase::Running,
                Some(10),
                3_500,
                "srv",
            )],
            None,
            None,
        ),
    );
    assert!(!refresh);
    assert!(changed);
    assert_eq!(ids(&state), ["server"]);

    // One millisecond earlier does not cover it; the local row is restored and
    // ordered after anchored server rows.
    let store = NarrativeStore::new();
    store.begin_optimistic("uncovered", 5_000, "x");
    let (_, changed, state) = absorb(
        &store,
        &snapshot_event_json(
            "uncovered",
            1,
            vec![segment(
                "server",
                NarrativePhase::Running,
                Some(10),
                3_499,
                "srv",
            )],
            None,
            None,
        ),
    );
    assert!(changed);
    assert_eq!(ids(&state), ["server", "local-pending-0000000000005000-x"]);
    let restored = &state.segments[1];
    assert_eq!(restored.phase, NarrativePhase::Starting);
    assert_eq!(restored.focus, OPTIMISTIC_FOCUS);
    assert_eq!(restored.started_at, 5_000);

    // A server row started after the placeholder always covers it.
    let store = NarrativeStore::new();
    store.begin_optimistic("after", 5_000, "x");
    let (_, _, state) = absorb(
        &store,
        &snapshot_event_json(
            "after",
            1,
            vec![segment(
                "server",
                NarrativePhase::Running,
                Some(10),
                5_001,
                "srv",
            )],
            None,
            None,
        ),
    );
    assert_eq!(ids(&state), ["server"]);

    // An empty snapshot restores the placeholder because no server row covers it.
    let store = NarrativeStore::new();
    store.begin_optimistic("empty-snap", 5_000, "x");
    let (_, changed, state) = absorb(
        &store,
        &snapshot_event_json("empty-snap", 1, Vec::new(), None, None),
    );
    assert!(changed);
    assert_eq!(state.revision, 1);
    assert_eq!(ids(&state), ["local-pending-0000000000005000-x"]);

    // Multiple locals: only the uncovered one is restored.
    let store = NarrativeStore::new();
    store.begin_optimistic("mixed", 2_000, "old");
    store.begin_optimistic("mixed", 7_000, "new");
    let (_, _, state) = absorb(
        &store,
        &snapshot_event_json(
            "mixed",
            1,
            vec![segment(
                "server",
                NarrativePhase::Running,
                Some(10),
                5_000,
                "srv",
            )],
            None,
            None,
        ),
    );
    // 5000 + 1500 covers 2000 but not 7000.
    assert_eq!(
        ids(&state),
        ["server", "local-pending-0000000000007000-new"]
    );

    // A stale snapshot is ignored and does not duplicate an existing local row.
    let store = NarrativeStore::new();
    absorb(
        &store,
        &update_event_json(
            "stale-snap",
            5,
            segment("live", NarrativePhase::Running, Some(10), 4_000, "live"),
            None,
        ),
    );
    store.begin_optimistic("stale-snap", 5_000, "x");
    let (refresh, changed, state) = absorb(
        &store,
        &snapshot_event_json(
            "stale-snap",
            1,
            vec![segment("old", NarrativePhase::Completed, Some(1), 1, "old")],
            None,
            None,
        ),
    );
    assert!(!refresh);
    assert!(!changed);
    assert_eq!(state.revision, 5);
    assert_eq!(ids(&state), ["live", "local-pending-0000000000005000-x"]);

    // Snapshot provenance and active answer still flow through the reducer.
    let store = NarrativeStore::new();
    let snap_provenance = provenance("snap", "Snapshot parent");
    let answer = NarrativeAnswerEvent {
        session_id: "meta".to_string(),
        segment_id: "server".to_string(),
        turn: Some(4),
        delta: "partial".to_string(),
        full: true,
        r#final: false,
    };
    let (_, _, state) = absorb(
        &store,
        &snapshot_event_json(
            "meta",
            2,
            vec![segment(
                "server",
                NarrativePhase::Running,
                Some(10),
                1,
                "srv",
            )],
            Some(answer),
            Some(snap_provenance.clone()),
        ),
    );
    assert_eq!(state.answers["server"].text, "partial");
    assert!(!state.answers["server"].r#final);
    assert_eq!(state.provenance, Some(snap_provenance));
}

#[test]
fn absorb_answer_semantics_and_final_refresh() {
    let store = NarrativeStore::new();
    let session = "s";

    let (refresh, changed, state) = absorb(
        &store,
        &answer_event_json(session, "seg", "你", false, false),
    );
    assert!(!refresh);
    assert!(changed);
    assert_eq!(state.answers["seg"].text, "你");
    assert!(!state.answers["seg"].r#final);
    assert_eq!(state.revision, 0);
    assert!(state.segments.is_empty());

    let (_, _, state) = absorb(
        &store,
        &answer_event_json(session, "seg", "好", false, false),
    );
    assert_eq!(state.answers["seg"].text, "你好");

    let (refresh, changed, state) = absorb(
        &store,
        &answer_event_json(session, "seg", "替换", true, false),
    );
    assert!(!refresh);
    assert!(changed);
    assert_eq!(state.answers["seg"].text, "替换");
    assert!(!state.answers["seg"].r#final);

    let (refresh, changed, state) =
        absorb(&store, &answer_event_json(session, "seg", "!", false, true));
    assert!(refresh);
    assert!(changed);
    assert_eq!(state.answers["seg"].text, "替换!");
    assert!(state.answers["seg"].r#final);

    // A repeated identical final answer leaves the state unchanged, yet a final
    // answer still refreshes the conversation.
    let (refresh, changed, state) = absorb(
        &store,
        &answer_event_json(session, "seg", "done", true, true),
    );
    assert!(refresh);
    assert!(changed);
    assert_eq!(state.answers["seg"].text, "done");
    let (refresh, changed, state) = absorb(
        &store,
        &answer_event_json(session, "seg", "done", true, true),
    );
    assert!(refresh);
    assert!(!changed);
    assert_eq!(state.answers["seg"].text, "done");

    // Desktop's text-only answer replaces the answer text.
    let desktop = r#"{"kind":"answer","event":{"sessionId":"s","segmentId":"desktop","text":"完整正文","final":false}}"#;
    let (refresh, changed, state) = absorb(&store, desktop);
    assert!(!refresh);
    assert!(changed);
    assert_eq!(state.answers["desktop"].text, "完整正文");
    assert!(!state.answers["desktop"].r#final);

    // Empty session id is ignored even for a final answer.
    let before = store.len();
    let (refresh, changed, state) =
        absorb(&store, &answer_event_json("", "seg", "ignored", true, true));
    assert!(!refresh);
    assert!(!changed);
    assert_eq!(state, NarrativeState::new(""));
    assert_eq!(store.len(), before);
}

#[test]
fn live_focus_selection_and_trimming() {
    let store = NarrativeStore::new();
    assert!(store.live_focus("unknown").is_none());
    store.prime_json("empty", "null").unwrap();
    assert!(store.state("empty").segments.is_empty());
    assert!(store.live_focus("empty").is_none());

    // Settled rows use summary before focus; no live row falls back to the last.
    let store = NarrativeStore::new();
    let mut first = segment("first", NarrativePhase::Completed, Some(10), 1, "f1");
    first.summary = Some("  first summary  ".to_string());
    let second = segment("second", NarrativePhase::Completed, Some(20), 2, "f2");
    absorb(
        &store,
        &snapshot_event_json("s", 1, vec![first, second], None, None),
    );
    assert_eq!(store.live_focus("s").as_deref(), Some("f2"));

    let mut summarized = segment("sum", NarrativePhase::Completed, Some(10), 1, "focus");
    summarized.summary = Some("  done summary \n".to_string());
    absorb(
        &store,
        &snapshot_event_json("summary", 1, vec![summarized], None, None),
    );
    assert_eq!(store.live_focus("summary").as_deref(), Some("done summary"));

    // A present but blank summary wins over focus, then trims to nil.
    let mut blank_summary = segment("blank", NarrativePhase::Completed, Some(10), 1, "focus");
    blank_summary.summary = Some("   \n".to_string());
    absorb(
        &store,
        &snapshot_event_json("blank-summary", 1, vec![blank_summary], None, None),
    );
    assert!(store.live_focus("blank-summary").is_none());

    let blank_focus = segment("blank", NarrativePhase::Completed, Some(10), 1, " \t ");
    absorb(
        &store,
        &snapshot_event_json("blank-focus", 1, vec![blank_focus], None, None),
    );
    assert!(store.live_focus("blank-focus").is_none());

    // The last live row in reading order wins even when a later settled row
    // exists; a live row reads focus and ignores summary.
    let mut live_earlier = segment(
        "live",
        NarrativePhase::Running,
        Some(10),
        1,
        "  live focus  ",
    );
    live_earlier.summary = Some("ignored summary".to_string());
    let later_done = segment(
        "later",
        NarrativePhase::Completed,
        Some(20),
        2,
        "later focus",
    );
    absorb(
        &store,
        &snapshot_event_json(
            "live-earlier",
            1,
            vec![live_earlier, later_done],
            None,
            None,
        ),
    );
    assert_eq!(
        store.live_focus("live-earlier").as_deref(),
        Some("live focus")
    );

    // Multiple live rows: the later one in reading order wins.
    absorb(
        &store,
        &snapshot_event_json(
            "two-live",
            1,
            vec![
                segment("l1", NarrativePhase::WaitingUser, Some(1), 1, "first live"),
                segment("l2", NarrativePhase::Running, Some(2), 2, "second live"),
            ],
            None,
            None,
        ),
    );
    assert_eq!(store.live_focus("two-live").as_deref(), Some("second live"));

    // An optimistic local row sorts after anchored history and is selected as
    // the active focus.
    let store = NarrativeStore::new();
    absorb(
        &store,
        &update_event_json(
            "local",
            1,
            segment("done", NarrativePhase::Completed, Some(10), 1, "done"),
            None,
        ),
    );
    store.begin_optimistic("local", 100, "tok");
    assert_eq!(
        store.live_focus("local").as_deref(),
        Some("Understanding your request…")
    );

    let blank_live = segment("blank-live", NarrativePhase::Running, Some(1), 1, "   ");
    absorb(
        &store,
        &snapshot_event_json("blank-live", 1, vec![blank_live], None, None),
    );
    assert!(store.live_focus("blank-live").is_none());
}

#[test]
fn provenance_memory_rules() {
    let store = NarrativeStore::new();
    let p1 = provenance("d1", "One");
    let p2 = provenance("d2", "Two");

    absorb(
        &store,
        &update_event_json(
            "s",
            1,
            segment("a", NarrativePhase::Running, Some(1), 1, "a"),
            Some(p1.clone()),
        ),
    );
    assert_eq!(store.provenance("s"), Some(p1.clone()));

    // An update without provenance keeps the stored lineage.
    absorb(
        &store,
        &update_event_json(
            "s",
            2,
            segment("a", NarrativePhase::Running, Some(1), 1, "b"),
            None,
        ),
    );
    assert_eq!(store.provenance("s"), Some(p1));

    // A snapshot with provenance replaces it; a snapshot without keeps it.
    absorb(
        &store,
        &snapshot_event_json("s", 3, Vec::new(), None, Some(p2.clone())),
    );
    assert_eq!(store.provenance("s"), Some(p2.clone()));
    absorb(&store, &snapshot_event_json("s", 4, Vec::new(), None, None));
    assert_eq!(store.provenance("s"), Some(p2));
    assert!(store.provenance("missing").is_none());
}

#[test]
fn multiple_sessions_are_independent_and_clear() {
    let store = NarrativeStore::new();
    let p1 = provenance("d1", "Parent");
    absorb(
        &store,
        &update_event_json(
            "one",
            3,
            segment("a", NarrativePhase::Running, Some(10), 1, "session one"),
            Some(p1.clone()),
        ),
    );
    store.begin_optimistic("two", 200, "tok");
    absorb(
        &store,
        &answer_event_json("two", "b", "session two", true, true),
    );
    let (_, _, two_after_update) = absorb(
        &store,
        &update_event_json(
            "two",
            0,
            segment(
                "server",
                NarrativePhase::Completed,
                Some(5),
                300,
                "two done",
            ),
            None,
        ),
    );
    // A new segment at revision 0 drops the local placeholder on session two.
    assert_eq!(ids(&two_after_update), ["server"]);

    let one = store.state("one");
    let two = store.state("two");
    assert_eq!(one.revision, 3);
    assert_eq!(ids(&one), ["a"]);
    assert_eq!(one.answers.len(), 0);
    assert_eq!(one.provenance, Some(p1));
    assert_eq!(two.revision, 0);
    assert_eq!(ids(&two), ["server"]);
    assert_eq!(two.answers["b"].text, "session two");
    assert!(two.provenance.is_none());

    assert_eq!(store.live_focus("one").as_deref(), Some("session one"));
    assert_eq!(store.live_focus("two").as_deref(), Some("two done"));
    assert!(store.is_live("one", None, None));
    assert!(!store.is_live("two", None, None));

    store.clear_session("one");
    assert_eq!(store.state("one"), NarrativeState::new("one"));
    assert!(store.provenance("one").is_none());
    assert!(store.live_focus("one").is_none());
    assert_eq!(store.state("two"), two);

    store.clear();
    assert!(store.is_empty());
    assert_eq!(store.state("two"), NarrativeState::new("two"));
}

#[test]
fn is_live_uses_flow_rules_with_turn_context() {
    let store = NarrativeStore::new();
    absorb(
        &store,
        &update_event_json(
            "done",
            1,
            segment("done-row", NarrativePhase::Completed, Some(1), 1, "done"),
            None,
        ),
    );
    assert!(!store.is_live("done", None, None));
    assert!(!store.is_live("done", None, Some(true)));

    let store = NarrativeStore::new();
    absorb(
        &store,
        &update_event_json(
            "live",
            1,
            segment("live-row", NarrativePhase::Running, Some(1), 1, "live"),
            None,
        ),
    );
    assert!(store.is_live("live", None, None));
    assert!(store.is_live("live", None, Some(true)));
    // Without a latest turn, session_running false does not override a live row.
    assert!(store.is_live("live", None, Some(false)));

    let ended_ms = 1_700_000_000_000_i64;
    let latest = ConversationTurn {
        turn: Some(45),
        ended_at_ms: Some(ended_ms),
        end_inferred: None,
        first_seq: Some(900),
        end_seq: Some(950),
        item_seqs: Vec::new(),
    };
    let mut zombie = segment(
        "turn-9-seg-0",
        NarrativePhase::Running,
        Some(100),
        ended_ms - 1,
        "zombie",
    );
    zombie.turn = Some(9);
    let mut completed = segment(
        "turn-45-seg-0",
        NarrativePhase::Completed,
        Some(900),
        ended_ms - 20,
        "done",
    );
    completed.turn = Some(45);
    let mut running = segment(
        "turn-45-seg-1",
        NarrativePhase::Running,
        Some(900),
        ended_ms - 5,
        "working",
    );
    running.turn = Some(45);
    let mut pending = segment(
        "local-pending-0001700000002000",
        NarrativePhase::Starting,
        None,
        ended_ms + 2,
        OPTIMISTIC_FOCUS,
    );
    pending.turn = None;

    // Zombie forever-running old turn is superseded by the ended current turn.
    absorb(
        &store,
        &snapshot_event_json(
            "zombie",
            1,
            vec![zombie.clone(), completed.clone()],
            None,
            None,
        ),
    );
    assert!(!store.is_live("zombie", Some(&latest), Some(false)));

    // A live row for the current turn keeps the session live.
    absorb(
        &store,
        &snapshot_event_json("current", 1, vec![zombie.clone(), running], None, None),
    );
    assert!(store.is_live("current", Some(&latest), Some(false)));

    // A fresh local pending row sent after the turn ended keeps it live.
    absorb(
        &store,
        &snapshot_event_json("pending", 1, vec![zombie, completed, pending], None, None),
    );
    assert!(store.is_live("pending", Some(&latest), Some(false)));
}

#[test]
fn local_pending_helpers_follow_swift_order_and_cover_rules() {
    let local_a = segment(
        "local-pending-0000000000000100-a",
        NarrativePhase::Starting,
        None,
        100,
        "a",
    );
    let local_b = segment(
        "local-pending-0000000000000100-b",
        NarrativePhase::Starting,
        None,
        100,
        "b",
    );
    let local_c = segment(
        "local-pending-0000000000000200-c",
        NarrativePhase::Starting,
        None,
        200,
        "c",
    );
    let server = segment("server", NarrativePhase::Running, Some(1), 50, "srv");

    assert!(is_local_pending(&local_a));
    assert!(!is_local_pending(&server));

    // No locals: unchanged.
    let unchanged = dropping_oldest_local_pending(vec![server.clone()]);
    assert_eq!(unchanged, vec![server.clone()]);

    // Tie on startedAt falls back to segmentId; nonlocals stay in place.
    let dropped = dropping_oldest_local_pending(vec![
        server.clone(),
        local_b.clone(),
        local_a.clone(),
        local_c.clone(),
    ]);
    assert_eq!(
        segment_ids(&dropped),
        [
            "server",
            "local-pending-0000000000000100-b",
            "local-pending-0000000000000200-c"
        ]
    );

    // Older start time is dropped first.
    let dropped = dropping_oldest_local_pending(vec![local_c.clone(), local_a.clone()]);
    assert_eq!(segment_ids(&dropped), ["local-pending-0000000000000200-c"]);

    // Exactly 1500ms before the local start covers it; 1499ms does not.
    let local_2500 = segment(
        "local-pending-0000000000002500-d",
        NarrativePhase::Starting,
        None,
        2500,
        "d",
    );
    let covered_exact = restoring_uncovered_locals(
        std::slice::from_ref(&local_2500),
        &[segment(
            "server",
            NarrativePhase::Running,
            Some(1),
            1000,
            "exact",
        )],
    );
    assert_eq!(covered_exact.len(), 1);
    let uncovered_exact = restoring_uncovered_locals(
        std::slice::from_ref(&local_2500),
        &[segment(
            "server",
            NarrativePhase::Running,
            Some(1),
            999,
            "one ms early",
        )],
    );
    assert_eq!(uncovered_exact.len(), 2);
    assert_eq!(uncovered_exact[1].segment_id, local_2500.segment_id);

    // A local-pending row inside the snapshot does not cover another local.
    let local_only_snapshot = restoring_uncovered_locals(
        std::slice::from_ref(&local_b),
        std::slice::from_ref(&local_c),
    );
    assert_eq!(local_only_snapshot.len(), 2);

    // Existing local ids are not duplicated.
    let existing_segments = [local_a.clone()];
    let existing = restoring_uncovered_locals(std::slice::from_ref(&local_a), &existing_segments);
    assert_eq!(existing.len(), 1);
}

#[test]
fn absorb_result_json_shape_and_invalid_payloads() {
    let store = NarrativeStore::new();
    let raw = store
        .absorb_json(&update_event_json(
            "s",
            1,
            segment("a", NarrativePhase::Running, Some(1), 1, "a"),
            None,
        ))
        .unwrap();
    let value = parse_json(&raw).unwrap();
    let JsonValue::Object(object) = value else {
        panic!("result must be an object");
    };
    assert_eq!(
        object
            .get("refreshConversation")
            .and_then(JsonValue::as_bool),
        Some(true)
    );
    assert_eq!(
        object.get("changed").and_then(JsonValue::as_bool),
        Some(true)
    );
    let state = NarrativeState::from_value(object.get("state").unwrap()).unwrap();
    assert_eq!(state.session_id, "s");
    assert_eq!(ids(&state), ["a"]);

    // Malformed inputs are rejected without changing the store.
    let before = store.state("s");
    assert!(store.absorb_json("{").is_err());
    assert!(store.absorb_json("[]").is_err());
    assert!(store.absorb_json(r#"{"kind":"nope","event":{}}"#).is_err());
    assert!(store.absorb_json(r#"{"kind":"update"}"#).is_err());
    assert!(store
        .absorb_json(r#"{"kind":"update","event":{"sessionId":"s","revision":2}}"#)
        .is_err());
    assert!(store.prime_json("s", "not json").is_err());
    assert!(store.prime_json("s", r#"{"narratives":"bad"}"#).is_err());
    assert!(store.prime_json("s", r#"{"provenance":42}"#).is_err());
    assert_eq!(store.state("s"), before);
}
