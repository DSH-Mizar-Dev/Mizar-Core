//! Ports of iOS `NarrativeReducerTests` and the narrative cases in
//! `OpenCodeSeqTests` / `StreamFoldTests`.

use std::collections::BTreeSet;

use mizar_narrative::{
    parse_json, AssistantContentEntry, ConversationTurn, DelegationProvenance, DelegationTarget,
    NarrativeAction, NarrativeActionKind, NarrativeActionStatus, NarrativeAnswerEvent,
    NarrativeEvent, NarrativeFlow, NarrativePhase, NarrativeReducer, NarrativeState,
    NarrativeTurnLayout, NarrativeTurnLayoutItem, NarrativeTurnRole, NarrativeTurnRow,
    NarrativeUpdateEvent, SessionNarrativeSnapshot, SessionNarrativeStore, TurnLayoutInput,
    TurnNarrativeSegment,
};

const TURN3_START: i64 = 1_798_016_797_914_000_000;
const TURN3_USER: i64 = 1_798_016_797_914_000_001;
const TURN3_START_ROUNDED: i64 = 1_798_016_797_913_999_872;
const TURN3_USER_ROUNDED: i64 = 1_798_016_797_914_000_128;
const TURN4_USER: i64 = 1_798_016_797_803_000_001;
const TURN4_ROUNDED: i64 = 1_798_016_797_803_000_064;

#[test]
fn lineage_decodes_nulls() {
    let target = DelegationTarget::from_json(
        r#"{"delegationId":"d1","route":"local","targetHostId":null,"targetHostName":"这台手机","targetEngine":"local","targetSessionId":"s2"}"#,
    )
    .unwrap();
    assert!(target.target_host_id.is_none());
    assert!(!target.archived);

    let omitted = DelegationTarget::from_json(
        r#"{"delegationId":"d1","route":"local","targetHostName":"这台手机","targetEngine":"local","targetSessionId":"s2","archived":true}"#,
    )
    .unwrap();
    assert!(omitted.target_host_id.is_none());
    assert!(omitted.archived);

    let provenance = DelegationProvenance::from_json(
        r#"{"delegationId":"d1","route":"local","callerHostId":"h","callerHostName":"phone","callerEngine":"local","callerSessionId":"s","callerTitle":null}"#,
    )
    .unwrap();
    assert!(provenance.caller_title.is_none());
    assert!(provenance.prompt_preview.is_none());
}

#[test]
fn segment_and_answer_decode() {
    let segment = TurnNarrativeSegment::from_json(
        r#"{"segmentId":"seg","phase":"starting","focus":"正在理解你的请求…","startedAt":10,"turn":null}"#,
    )
    .unwrap();
    assert!(segment.turn.is_none());
    assert!(segment.anchor_seq.is_none());
    assert!(segment.items.is_empty());

    let appended = NarrativeAnswerEvent::from_json(
        r#"{"sessionId":"s","segmentId":"seg","delta":"已","full":false,"final":false}"#,
    )
    .unwrap();
    assert!(!appended.full);
    assert!(!appended.r#final);
    assert!(appended.turn.is_none());
    assert_eq!(appended.delta, "已");

    let replaced = NarrativeAnswerEvent::from_json(
        r#"{"sessionId":"s","segmentId":"seg","turn":2,"delta":"全部","full":true,"final":true}"#,
    )
    .unwrap();
    assert!(replaced.full);
    assert!(replaced.r#final);
    assert_eq!(replaced.turn, Some(2));

    let missing_flag = NarrativeAnswerEvent::from_json(
        r#"{"sessionId":"s","segmentId":"seg","delta":"keep","final":true}"#,
    )
    .unwrap();
    assert!(!missing_flag.full);
    assert!(missing_flag.r#final);
    assert_eq!(missing_flag.delta, "keep");

    let null_flag = NarrativeAnswerEvent::from_json(
        r#"{"sessionId":"s","segmentId":"seg","delta":"keep","full":null,"final":null}"#,
    )
    .unwrap();
    assert!(!null_flag.full);
    assert!(!null_flag.r#final);

    let legacy = NarrativeAnswerEvent::from_json(
        r#"{"sessionId":"s","segmentId":"seg","delta":"old","full":"replacement text","final":false}"#,
    )
    .unwrap();
    assert!(legacy.full);
    assert_eq!(legacy.delta, "replacement text");

    let empty_string = NarrativeAnswerEvent::from_json(
        r#"{"sessionId":"s","segmentId":"seg","delta":"keep","full":"","final":false}"#,
    )
    .unwrap();
    assert!(!empty_string.full);
    assert_eq!(empty_string.delta, "keep");

    let encoded = NarrativeAnswerEvent {
        session_id: "s".into(),
        segment_id: "seg".into(),
        turn: None,
        delta: "x".into(),
        full: true,
        r#final: false,
    }
    .to_value();
    assert_eq!(
        encoded
            .get("full")
            .and_then(mizar_narrative::JsonValue::as_bool),
        Some(true)
    );
    assert_eq!(
        encoded
            .get("final")
            .and_then(mizar_narrative::JsonValue::as_bool),
        Some(false)
    );
}

#[test]
fn answer_appends_then_replaces() {
    let mut store = SessionNarrativeStore::new("s");
    let value = parse_json(
        r#"{"sessionId":"s","segmentId":"seg","delta":"已","full":false,"final":false}"#,
    )
    .unwrap();
    store.apply(NarrativeReducer::decode("narrative.answer", &value).unwrap());
    store.apply(NarrativeEvent::Answer(answer(
        "s", "seg", "修好", false, false,
    )));
    assert_eq!(store.state().answers["seg"].text, "已修好");
    assert!(!store.state().answers["seg"].r#final);

    store.apply(NarrativeEvent::Answer(answer(
        "s",
        "seg",
        "全部替换",
        true,
        true,
    )));
    assert_eq!(store.state().answers["seg"].text, "全部替换");
    assert!(store.state().answers["seg"].r#final);

    store.apply(NarrativeEvent::Answer(answer(
        "other", "seg", "no", true, true,
    )));
    assert_eq!(store.state().answers["seg"].text, "全部替换");
}

#[test]
fn desktop_snapshot_answer_decodes() {
    let snapshot = SessionNarrativeSnapshot::from_json(
        r#"{"sessionId":"sess-rust","revision":4,"segments":[{"segmentId":"seg","phase":"running","focus":"正在写回复","startedAt":10}],"activeAnswer":{"segmentId":"seg","turn":4,"text":"修好了","final":false}}"#,
    )
    .unwrap();
    let active = snapshot.active_answer.unwrap();
    assert_eq!(active.session_id, "sess-rust");
    assert_eq!(active.segment_id, "seg");
    assert_eq!(active.turn, Some(4));
    assert_eq!(active.delta, "修好了");
    assert!(active.full);
    assert!(!active.r#final);
    assert_eq!(snapshot.segments.len(), 1);
}

#[test]
fn dance_b_keeps_batch_order() {
    let flow = NarrativeFlow::partition(vec![
        read_row("a", NarrativeActionStatus::Done, 100, Some(1_000)),
        read_row("b", NarrativeActionStatus::Done, 2_000, Some(2_300)),
        read_row("c", NarrativeActionStatus::Done, 2_100, Some(2_200)),
        row(
            "newer",
            NarrativeActionStatus::Running,
            4_000,
            None,
            "newer.swift",
            NarrativeActionKind::Read,
            None,
        ),
        row(
            "older",
            NarrativeActionStatus::Running,
            2_500,
            None,
            "older.swift",
            NarrativeActionKind::Read,
            None,
        ),
    ]);
    assert_eq!(action_ids(&flow.completed_flow), ["a", "b", "c"]);
    assert_eq!(action_ids(&flow.active_cluster), ["older", "newer"]);
    assert_eq!(action_ids(&flow.all()), ["a", "b", "c", "older", "newer"]);
}

#[test]
fn batch_window_is_150_and_restores_only_overlapping_shorts() {
    assert_eq!(NarrativeFlow::BATCH_WINDOW_MS, 150);
    let within = NarrativeFlow::partition(vec![
        read_row("b", NarrativeActionStatus::Done, 0, Some(1_150)),
        read_row("c", NarrativeActionStatus::Done, 900, Some(1_000)),
    ]);
    assert_eq!(action_ids(&within.completed_flow), ["b", "c"]);

    let outside = NarrativeFlow::partition(vec![
        read_row("b", NarrativeActionStatus::Done, 0, Some(1_151)),
        read_row("c", NarrativeActionStatus::Done, 900, Some(1_000)),
    ]);
    assert_eq!(action_ids(&outside.completed_flow), ["c", "b"]);

    let no_overlap = NarrativeFlow::partition(vec![
        read_row("b", NarrativeActionStatus::Done, 1_100, Some(1_150)),
        read_row("c", NarrativeActionStatus::Done, 900, Some(1_000)),
    ]);
    assert_eq!(action_ids(&no_overlap.completed_flow), ["c", "b"]);

    let mut long = read_row("b", NarrativeActionStatus::Done, 0, Some(1_150));
    long.long_running = true;
    let separated = NarrativeFlow::partition(vec![
        long,
        read_row("c", NarrativeActionStatus::Done, 900, Some(1_000)),
    ]);
    assert_eq!(action_ids(&separated.completed_flow), ["c", "b"]);
}

#[test]
fn coalesce_groups_only_trivial_local_rows() {
    let delegated = DelegationTarget {
        delegation_id: "d1".into(),
        route: "local".into(),
        target_host_id: None,
        target_host_name: "这台手机".into(),
        target_engine: "local".into(),
        target_session_id: "child".into(),
        archived: false,
    };
    let merged = NarrativeFlow::coalesce(vec![
        read_row("1", NarrativeActionStatus::Done, 1, Some(2)),
        read_row("2", NarrativeActionStatus::Done, 3, Some(4)),
        row(
            "3",
            NarrativeActionStatus::Done,
            5,
            Some(6),
            "AppModel.swift",
            NarrativeActionKind::Remote,
            None,
        ),
        row(
            "4",
            NarrativeActionStatus::Done,
            7,
            Some(8),
            "AppModel.swift",
            NarrativeActionKind::Subagent,
            None,
        ),
        row(
            "5",
            NarrativeActionStatus::Done,
            9,
            Some(10),
            "AppModel.swift",
            NarrativeActionKind::Read,
            Some(delegated),
        ),
    ]);
    assert_eq!(
        merged.iter().map(|action| action.kind).collect::<Vec<_>>(),
        [
            NarrativeActionKind::Group,
            NarrativeActionKind::Remote,
            NarrativeActionKind::Subagent,
            NarrativeActionKind::Read,
        ]
    );
    assert_eq!(merged[0].id, "group:1+2");
    assert_eq!(action_ids(&merged[0].children), ["1", "2"]);
    assert_eq!(
        merged[0].present_text,
        "正在多处查阅 AppModel.swift（2 处）"
    );
    assert_eq!(merged[0].past_text, "已查阅 AppModel.swift（2 处）");
}

#[test]
fn coalesce_leaves_server_groups_and_uses_english_verbs() {
    let mut left = read_row("1", NarrativeActionStatus::Done, 1, Some(2));
    left.kind = NarrativeActionKind::Edit;
    left.present_text = "Editing AppModel.swift".into();
    left.past_text = "Edited AppModel.swift".into();
    let mut right = left.clone();
    right.id = "2".into();
    let mut server = read_row("server", NarrativeActionStatus::Done, 3, Some(4));
    server.kind = NarrativeActionKind::Group;
    server.present_text = "kept".into();
    server.past_text = "kept".into();
    let merged = NarrativeFlow::coalesce(vec![left, right, server]);
    assert_eq!(merged[0].present_text, "Editing AppModel.swift (2)");
    assert_eq!(merged[0].past_text, "Edited AppModel.swift (2)");
    assert_eq!(merged[1].id, "server");
    assert_eq!(merged[1].kind, NarrativeActionKind::Group);
}

#[test]
fn revision_and_wake() {
    let mut store = SessionNarrativeStore::new("s");
    let done = segment(
        "same",
        NarrativePhase::Completed,
        None,
        Some(10),
        vec![read_row("1", NarrativeActionStatus::Done, 1, Some(2))],
    );
    store.apply(NarrativeEvent::Update(update("s", 2, done.clone(), None)));
    let live = segment(
        "same",
        NarrativePhase::Running,
        None,
        Some(10),
        vec![read_row("2", NarrativeActionStatus::Running, 9, None)],
    );
    store.apply(NarrativeEvent::Update(update("s", 3, live, None)));
    assert_eq!(store.state().segments.len(), 1);
    assert!(store.state().segments[0].is_live());
    assert_eq!(action_ids(&store.state().segments[0].items), ["2"]);

    store.apply(NarrativeEvent::Update(update("s", 1, done, None)));
    assert_eq!(store.state().revision, 3);
    assert!(store.state().segments[0].is_live());
    assert_eq!(action_ids(&store.state().segments[0].items), ["2"]);
}

#[test]
fn steer_splits_by_anchor() {
    let early = segment(
        "early",
        NarrativePhase::Completed,
        Some(4),
        Some(10),
        vec![],
    );
    let late = segment("late", NarrativePhase::Running, Some(4), Some(40), vec![]);
    let open = segment("open", NarrativePhase::Starting, Some(4), None, vec![]);
    let all = [late.clone(), open.clone(), early.clone()];
    assert_eq!(
        segment_ids(&NarrativeFlow::segments(Some(10), Some(40), &all)),
        ["early"]
    );
    assert_eq!(
        segment_ids(&NarrativeFlow::segments(Some(40), None, &all)),
        ["late", "open"]
    );
    assert!(NarrativeFlow::segments(None, None, &all).is_empty());
    let ordered = NarrativeState {
        session_id: "s".into(),
        revision: 0,
        segments: all.to_vec(),
        answers: std::collections::BTreeMap::new(),
        provenance: None,
    }
    .ordered_segments();
    assert_eq!(segment_ids(&ordered), ["early", "late", "open"]);
}

#[test]
fn union_replaces_same_id_and_keeps_double_nil() {
    assert!(NarrativeFlow::union(None, None).is_none());
    let early = segment(
        "early",
        NarrativePhase::Completed,
        Some(1),
        Some(10),
        vec![],
    );
    let late = segment("late", NarrativePhase::Running, Some(1), Some(20), vec![]);
    let mut replaced = early.clone();
    replaced.phase = NarrativePhase::Interrupted;
    let merged = NarrativeFlow::union(Some(&[early, late.clone()]), Some(&[replaced])).unwrap();
    assert_eq!(merged[0].phase, NarrativePhase::Interrupted);
    assert_eq!(merged[1].segment_id, "late");
    assert!(NarrativeFlow::union(Some(&[]), None).unwrap().is_empty());
    assert_eq!(
        NarrativeFlow::union(None, Some(std::slice::from_ref(&late))).unwrap(),
        vec![late]
    );
}

#[test]
fn assistant_history_survives_empty_live_stage() {
    let visibility = NarrativeFlow::assistant_content_visibility(
        &[
            AssistantContentEntry::User,
            AssistantContentEntry::Segment {
                segment: segment(
                    "seg-0",
                    NarrativePhase::Completed,
                    Some(1),
                    Some(100),
                    vec![],
                ),
                answer_text: None,
            },
            message("assistant-1", Some(150), "阶段一已完成"),
            AssistantContentEntry::Segment {
                segment: segment("seg-1", NarrativePhase::Running, Some(1), Some(160), vec![]),
                answer_text: None,
            },
        ],
        &[],
    );
    assert!(visibility.hidden_message_ids.is_empty());
    assert!(visibility.hidden_answer_segment_ids.is_empty());
}

#[test]
fn streaming_stage_does_not_hide_earlier_response() {
    let visibility = NarrativeFlow::assistant_content_visibility(
        &[
            AssistantContentEntry::User,
            AssistantContentEntry::Segment {
                segment: segment(
                    "seg-0",
                    NarrativePhase::Completed,
                    Some(1),
                    Some(100),
                    vec![],
                ),
                answer_text: None,
            },
            message("assistant-1", Some(150), "阶段一已完成"),
            AssistantContentEntry::Segment {
                segment: segment("seg-1", NarrativePhase::Running, Some(1), Some(160), vec![]),
                answer_text: Some("正在组织最终回复".into()),
            },
            message("assistant-2", Some(200), "正在组织最终回复"),
        ],
        &[],
    );
    assert_eq!(visibility.hidden_message_ids, names(&["assistant-2"]));
    assert!(visibility.hidden_answer_segment_ids.is_empty());
}

#[test]
fn settled_stage_only_replaces_its_paired_history() {
    let visibility = NarrativeFlow::assistant_content_visibility(
        &[
            AssistantContentEntry::User,
            AssistantContentEntry::Segment {
                segment: segment(
                    "seg-0",
                    NarrativePhase::Completed,
                    Some(1),
                    Some(100),
                    vec![],
                ),
                answer_text: None,
            },
            message("assistant-1", Some(150), "阶段一已完成"),
            AssistantContentEntry::Segment {
                segment: segment(
                    "seg-1",
                    NarrativePhase::Completed,
                    Some(1),
                    Some(160),
                    vec![],
                ),
                answer_text: Some("最终答复".into()),
            },
            message("assistant-2", Some(200), "最终答复"),
        ],
        &[],
    );
    assert_eq!(visibility.hidden_message_ids, names(&["assistant-2"]));
    assert!(visibility.hidden_answer_segment_ids.is_empty());
}

#[test]
fn opening_answer_is_not_repeated_below_its_tool() {
    let visibility = NarrativeFlow::assistant_content_visibility(
        &[
            AssistantContentEntry::User,
            message("assistant-0", Some(110), "  先看一下。  "),
            AssistantContentEntry::Segment {
                segment: segment("seg-0", NarrativePhase::Running, Some(1), Some(120), vec![]),
                answer_text: Some("先看一下。".into()),
            },
            message("assistant-1", Some(180), "接下来处理。"),
        ],
        &[],
    );
    assert!(visibility.hidden_message_ids.is_empty());
    assert_eq!(visibility.hidden_answer_segment_ids, names(&["seg-0"]));
}

#[test]
fn settled_truncated_prefix_keeps_history() {
    let visibility = NarrativeFlow::assistant_content_visibility(
        &[
            AssistantContentEntry::User,
            AssistantContentEntry::Segment {
                segment: segment(
                    "seg-0",
                    NarrativePhase::Completed,
                    Some(1),
                    Some(100),
                    vec![],
                ),
                answer_text: Some("最终答".into()),
            },
            message("assistant-1", Some(150), "最终答案完整"),
        ],
        &["seg-0"],
    );
    assert!(visibility.hidden_message_ids.is_empty());
    assert_eq!(visibility.hidden_answer_segment_ids, names(&["seg-0"]));
}

#[test]
fn multiple_history_messages_are_matched_precisely() {
    let stage = AssistantContentEntry::Segment {
        segment: segment(
            "seg-0",
            NarrativePhase::Completed,
            Some(1),
            Some(100),
            vec![],
        ),
        answer_text: Some("第二条完整答复".into()),
    };
    let exact = NarrativeFlow::assistant_content_visibility(
        &[
            AssistantContentEntry::User,
            stage,
            message("assistant-1", Some(120), "旧阶段消息"),
            message("assistant-2", Some(130), "第二条完整答复"),
        ],
        &[],
    );
    assert_eq!(exact.hidden_message_ids, names(&["assistant-2"]));
    assert!(exact.hidden_answer_segment_ids.is_empty());

    let joined = NarrativeFlow::assistant_content_visibility(
        &[
            AssistantContentEntry::User,
            AssistantContentEntry::Segment {
                segment: segment(
                    "seg-1",
                    NarrativePhase::Completed,
                    Some(1),
                    Some(100),
                    vec![],
                ),
                answer_text: Some("第一段正文\n第二段正文".into()),
            },
            message("assistant-3", Some(120), "第一段正文"),
            message("assistant-4", Some(130), "第二段正文"),
        ],
        &[],
    );
    assert_eq!(
        joined.hidden_message_ids,
        names(&["assistant-3", "assistant-4"])
    );
    assert!(joined.hidden_answer_segment_ids.is_empty());
}

#[test]
fn truncated_narrative_prefix() {
    let history = "截至 **22:53 CST**：完整425字回复...";
    assert!(NarrativeFlow::is_truncated_prefix("截至 **22:53", history));
    assert!(NarrativeFlow::is_truncated_prefix(
        "  截至 **22:53\n",
        history
    ));
    assert!(!NarrativeFlow::is_truncated_prefix(history, history));
    assert!(!NarrativeFlow::is_truncated_prefix(
        "完全不同的回复",
        history
    ));
    assert!(!NarrativeFlow::is_truncated_prefix("   ", history));
    assert!(!NarrativeFlow::is_truncated_prefix("截至 **22:53", " \n"));
}

#[test]
fn unanchored_claim_rejects_historical_turns() {
    let turn_started_ms = 1_700_000_000_000;
    let at = |delta_seconds: i64| turn_started_ms + delta_seconds * 1_000;
    let turn6 = claimed_segment(
        "turn-6-seg-2",
        Some(6),
        NarrativePhase::Interrupted,
        "已先处理 2 项",
        at(-3 * 3_600),
    );
    let turn8 = claimed_segment(
        "turn-8-seg-1",
        Some(8),
        NarrativePhase::Interrupted,
        "已先处理 56 项",
        at(-10 * 3_600),
    );
    let pending = claimed_segment(
        "local-pending-0000001700000005000",
        None,
        NarrativePhase::Starting,
        "Understanding your request…",
        at(5),
    );
    let ancient = claimed_segment(
        "turn-old-seg-0",
        None,
        NarrativePhase::Interrupted,
        "已先处理 56 项",
        at(-10 * 3_600),
    );
    assert!(!NarrativeFlow::claims_unanchored(
        &turn6,
        Some(45),
        Some(turn_started_ms)
    ));
    assert!(!NarrativeFlow::claims_unanchored(
        &turn8,
        Some(45),
        Some(turn_started_ms)
    ));
    assert!(NarrativeFlow::claims_unanchored(
        &pending,
        Some(45),
        Some(turn_started_ms)
    ));
    assert!(!NarrativeFlow::claims_unanchored(
        &ancient,
        Some(45),
        Some(turn_started_ms)
    ));
}

#[test]
fn zombie_running_segment_is_not_session_live() {
    let ended_ms = 1_700_000_000_000;
    let at = |delta_seconds: i64| ended_ms + delta_seconds * 1_000;
    let latest = ConversationTurn {
        turn: Some(45),
        ended_at_ms: Some(ended_ms),
        end_inferred: None,
        first_seq: Some(900),
        end_seq: Some(950),
        item_seqs: Vec::new(),
    };
    let zombie = live_segment(
        "turn-9-seg-0",
        Some(9),
        Some(100),
        NarrativePhase::Running,
        "仍在跑",
        at(-10 * 3_600),
        None,
    );
    let completed = live_segment(
        "turn-45-seg-0",
        Some(45),
        Some(900),
        NarrativePhase::Completed,
        "已完成",
        at(-20),
        Some(ended_ms),
    );
    let stale = narrative_state(
        "ses_d67391b83ffddal2IkO4E8AvG9",
        vec![zombie.clone(), completed.clone()],
    );
    assert!(!NarrativeFlow::is_session_live(
        &stale,
        Some(&latest),
        Some(false)
    ));

    let running = live_segment(
        "turn-45-seg-0",
        Some(45),
        Some(900),
        NarrativePhase::Running,
        "正在写回复",
        at(-5),
        None,
    );
    let live_turn = narrative_state(
        "ses_d67391b83ffddal2IkO4E8AvG9",
        vec![zombie.clone(), running],
    );
    assert!(NarrativeFlow::is_session_live(
        &live_turn,
        Some(&latest),
        Some(false)
    ));

    let pending = live_segment(
        "local-pending-0000001700000002000",
        None,
        None,
        NarrativePhase::Starting,
        "Understanding your request…",
        at(2),
        None,
    );
    let just_sent = narrative_state(
        "ses_d67391b83ffddal2IkO4E8AvG9",
        vec![zombie, completed, pending],
    );
    assert!(NarrativeFlow::is_session_live(
        &just_sent,
        Some(&latest),
        Some(false)
    ));
}

#[test]
fn narrative_anchor_stays_exact() {
    let data = parse_json(
        r#"{"sessionId":"s","revision":1,"segment":{"segmentId":"seg","phase":"running","focus":"查阅","startedAt":1,"turn":3,"anchorSeq":1798016797914000001}}"#,
    )
    .unwrap();
    let NarrativeEvent::Update(update) =
        NarrativeReducer::decode("narrative.update", &data).unwrap()
    else {
        panic!("narrative.update did not decode");
    };
    assert_eq!(update.segment.anchor_seq, Some(TURN3_USER));
    assert_eq!(update.segment.turn, Some(3));
    let encoded = update.segment.to_value().to_json();
    assert!(encoded.contains("1798016797914000001"));
}

#[test]
fn turn3_process_stays_above_the_answer() {
    let anchor = TURN3_USER;
    let proc = segment(
        "proc",
        NarrativePhase::Completed,
        Some(3),
        Some(anchor),
        vec![],
    );
    let assistant = TURN3_USER + 10_000;
    for order in [TURN3_START, TURN3_START_ROUNDED] {
        for user_seq in [TURN3_USER, TURN3_USER_ROUNDED] {
            let items = vec![
                item("user", Some(user_seq), NarrativeTurnRole::User),
                item("assistant", Some(assistant), NarrativeTurnRole::Assistant),
            ];
            let laid = layout(
                Some(3),
                Some(order),
                &items,
                std::slice::from_ref(&proc),
                Some(assistant + 1_000),
            );
            assert_eq!(
                row_labels(&laid),
                ["item:user", "narrative:proc", "item:assistant"]
            );
            assert!(process_stays_above_answers(&laid));
            assert_eq!(laid.owned_segment_ids, names(&["proc"]));
        }
    }
}

#[test]
fn turn4_does_not_leak_into_turn3() {
    let turn4 = segment(
        "turn4",
        NarrativePhase::Completed,
        Some(4),
        Some(TURN4_USER),
        vec![],
    );
    let turn3 = segment(
        "turn3",
        NarrativePhase::Completed,
        Some(3),
        Some(TURN3_USER),
        vec![],
    );
    let leaked = layout(
        Some(3),
        Some(TURN3_START_ROUNDED),
        &[
            item("user-3", Some(TURN3_USER_ROUNDED), NarrativeTurnRole::User),
            item(
                "assistant-3",
                Some(TURN3_USER + 5_000),
                NarrativeTurnRole::Assistant,
            ),
        ],
        &[turn3, turn4.clone()],
        None,
    );
    assert_eq!(leaked.owned_segment_ids, names(&["turn3"]));
    assert_eq!(
        row_labels(&leaked),
        ["item:user-3", "narrative:turn3", "item:assistant-3"]
    );

    let owned = layout(
        Some(4),
        Some(TURN4_ROUNDED),
        &[
            item("user-4", Some(TURN4_ROUNDED), NarrativeTurnRole::User),
            item(
                "assistant-4",
                Some(TURN4_ROUNDED + 5_000),
                NarrativeTurnRole::Assistant,
            ),
        ],
        &[turn4],
        Some(TURN4_ROUNDED + 9_000),
    );
    assert_eq!(owned.owned_segment_ids, names(&["turn4"]));
    assert_eq!(
        row_labels(&owned),
        ["item:user-4", "narrative:turn4", "item:assistant-4"]
    );
    assert!(process_stays_above_answers(&owned));
}

#[test]
fn leftover_stays_above_the_answer() {
    let late = segment(
        "late",
        NarrativePhase::Completed,
        Some(5),
        Some(1_060),
        vec![],
    );
    let laid = layout(
        Some(5),
        Some(1_000),
        &[
            item("user", Some(1_001), NarrativeTurnRole::User),
            item("assistant", Some(1_200), NarrativeTurnRole::Assistant),
        ],
        &[late],
        Some(1_050),
    );
    assert_eq!(
        row_labels(&laid),
        ["item:user", "narrative:late", "item:assistant"]
    );
    assert_eq!(laid.owned_segment_ids, names(&["late"]));
}

#[test]
fn steer_splits_under_each_user() {
    let first = segment(
        "first",
        NarrativePhase::Completed,
        Some(8),
        Some(150),
        vec![],
    );
    let second = segment(
        "second",
        NarrativePhase::Completed,
        Some(8),
        Some(250),
        vec![],
    );
    let laid = layout(
        Some(8),
        Some(100),
        &[
            item("user-1", Some(100), NarrativeTurnRole::User),
            item("assistant-1", Some(180), NarrativeTurnRole::Assistant),
            item("user-2", Some(200), NarrativeTurnRole::User),
            item("assistant-2", Some(280), NarrativeTurnRole::Assistant),
        ],
        &[second, first],
        Some(400),
    );
    assert_eq!(
        row_labels(&laid),
        [
            "item:user-1",
            "narrative:first",
            "item:assistant-1",
            "item:user-2",
            "narrative:second",
            "item:assistant-2",
        ]
    );
    assert!(process_stays_above_answers(&laid));
    assert_eq!(laid.owned_segment_ids, names(&["first", "second"]));
}

#[test]
fn stages_interleave_with_history_by_seq() {
    let laid = layout(
        Some(9),
        Some(100),
        &[
            item("user", Some(100), NarrativeTurnRole::User),
            item("assistant-1", Some(150), NarrativeTurnRole::Assistant),
            item("assistant-2", Some(200), NarrativeTurnRole::Assistant),
        ],
        &[
            segment(
                "seg-0",
                NarrativePhase::Completed,
                Some(9),
                Some(100),
                vec![],
            ),
            segment(
                "seg-1",
                NarrativePhase::Completed,
                Some(9),
                Some(160),
                vec![],
            ),
            segment(
                "seg-2",
                NarrativePhase::Completed,
                Some(9),
                Some(210),
                vec![],
            ),
        ],
        None,
    );
    assert_eq!(
        row_labels(&laid),
        [
            "item:user",
            "narrative:seg-0",
            "item:assistant-1",
            "narrative:seg-1",
            "item:assistant-2",
            "narrative:seg-2",
        ]
    );
    let ids = row_ids(&laid);
    assert_eq!(
        names(&ids.iter().map(String::as_str).collect::<Vec<_>>()).len(),
        ids.len()
    );
    let narrative_ids: Vec<&str> = ids
        .iter()
        .filter(|id| id.starts_with("narrative-"))
        .map(String::as_str)
        .collect();
    assert_eq!(
        narrative_ids,
        [
            "narrative-user",
            "narrative-user-seg-1",
            "narrative-user-seg-2"
        ]
    );
}

#[test]
fn opening_answer_precedes_first_tool_segment() {
    let laid = layout(
        Some(10),
        Some(100),
        &[
            item("user", Some(100), NarrativeTurnRole::User),
            item("assistant-0", Some(110), NarrativeTurnRole::Assistant),
            item("assistant-1", Some(180), NarrativeTurnRole::Assistant),
        ],
        &[segment(
            "seg-0",
            NarrativePhase::Completed,
            Some(10),
            Some(120),
            vec![],
        )],
        None,
    );
    assert_eq!(
        row_labels(&laid),
        [
            "item:user",
            "item:assistant-0",
            "narrative:seg-0",
            "item:assistant-1"
        ]
    );
}

#[test]
fn segment_precedes_same_seq_message() {
    let laid = layout(
        Some(11),
        Some(100),
        &[
            item("user", Some(100), NarrativeTurnRole::User),
            item("assistant", Some(150), NarrativeTurnRole::Assistant),
        ],
        &[segment(
            "seg-0",
            NarrativePhase::Completed,
            Some(11),
            Some(150),
            vec![],
        )],
        None,
    );
    assert_eq!(
        row_labels(&laid),
        ["item:user", "narrative:seg-0", "item:assistant"]
    );
}

#[test]
fn update_replaces_segment() {
    let mut store = SessionNarrativeStore::new("session");
    store.apply(NarrativeEvent::Update(update(
        "session",
        1,
        focused("a", NarrativePhase::Running, "First", None),
        None,
    )));
    store.apply(NarrativeEvent::Update(update(
        "session",
        2,
        focused("a", NarrativePhase::Completed, "Done", None),
        None,
    )));
    assert_eq!(store.state().segments.len(), 1);
    assert_eq!(store.state().segments[0].focus, "Done");
    assert_eq!(store.state().segments[0].phase, NarrativePhase::Completed);
    assert_eq!(store.state().revision, 2);
}

#[test]
fn answer_appends_until_full_frame_replaces_it() {
    let mut state = NarrativeState::new("session");
    state = NarrativeReducer::reduce(
        state,
        NarrativeEvent::Answer(answer("session", "a", "Hello", false, false)),
    );
    state = NarrativeReducer::reduce(
        state,
        NarrativeEvent::Answer(answer("session", "a", " there", false, false)),
    );
    assert_eq!(state.answers["a"].text, "Hello there");
    assert!(!state.answers["a"].r#final);
    state = NarrativeReducer::reduce(
        state,
        NarrativeEvent::Answer(answer("session", "a", "Replaced", true, true)),
    );
    assert_eq!(state.answers["a"].text, "Replaced");
    assert!(state.answers["a"].r#final);
}

#[test]
fn snapshot_replaces_segments_and_keeps_provenance() {
    let provenance = sample_provenance("dep", "lan", "mac", "Mac Studio", "codex:caller");
    let mut state = NarrativeReducer::reduce(
        NarrativeState::new("session"),
        NarrativeEvent::Update(update(
            "session",
            1,
            focused("old", NarrativePhase::Running, "Reading the session", None),
            Some(provenance.clone()),
        )),
    );
    state = NarrativeReducer::reduce(
        state,
        NarrativeEvent::Snapshot(SessionNarrativeSnapshot {
            session_id: "session".into(),
            revision: 4,
            segments: vec![focused(
                "new",
                NarrativePhase::Completed,
                "Reading the session",
                None,
            )],
            active_answer: None,
            provenance: None,
        }),
    );
    assert_eq!(segment_ids(&state.segments), ["new"]);
    assert_eq!(state.provenance, Some(provenance));
    assert_eq!(state.revision, 4);
}

#[test]
fn provenance_sticks_when_a_later_update_omits_it() {
    let provenance = sample_provenance("dep", "local", "local-kernel", "", "codex:caller");
    let mut state = NarrativeReducer::reduce(
        NarrativeState::new("session"),
        NarrativeEvent::Update(update(
            "session",
            1,
            focused("a", NarrativePhase::Running, "Reading the session", None),
            Some(provenance.clone()),
        )),
    );
    state = NarrativeReducer::reduce(
        state,
        NarrativeEvent::Update(update(
            "session",
            2,
            focused("a", NarrativePhase::Running, "Still", None),
            None,
        )),
    );
    assert_eq!(state.provenance, Some(provenance));
}

#[test]
fn lower_revision_is_ignored() {
    let mut state = NarrativeReducer::reduce(
        NarrativeState::new("session"),
        NarrativeEvent::Update(update(
            "session",
            5,
            focused("a", NarrativePhase::Running, "Current", None),
            None,
        )),
    );
    state = NarrativeReducer::reduce(
        state,
        NarrativeEvent::Update(update(
            "session",
            4,
            focused("b", NarrativePhase::Running, "Stale", None),
            None,
        )),
    );
    assert_eq!(state.revision, 5);
    assert_eq!(segment_ids(&state.segments), ["a"]);
    assert_eq!(state.segments[0].focus, "Current");
}

#[test]
fn dropped_link_marks_only_the_live_row_interrupted() {
    let mut store = SessionNarrativeStore::new("session");
    store.apply(NarrativeEvent::Update(update(
        "session",
        1,
        focused("live", NarrativePhase::Running, "Reading the session", None),
        None,
    )));
    store.apply(NarrativeEvent::Update(update(
        "session",
        2,
        focused("done", NarrativePhase::Completed, "Finished", None),
        None,
    )));
    store.mark_link_interrupted("The connection dropped");
    let live = store
        .state()
        .segments
        .iter()
        .find(|segment| segment.segment_id == "live")
        .unwrap();
    let done = store
        .state()
        .segments
        .iter()
        .find(|segment| segment.segment_id == "done")
        .unwrap();
    assert_eq!(live.phase, NarrativePhase::Interrupted);
    assert_eq!(live.focus, "The connection dropped");
    assert_eq!(done.phase, NarrativePhase::Completed);
    assert_eq!(done.focus, "Finished");
}

#[test]
fn unknown_phase_kind_and_status_fall_back() {
    let segment = TurnNarrativeSegment::from_json(r#"{"segmentId":"seg","phase":"nope"}"#).unwrap();
    assert_eq!(segment.phase, NarrativePhase::Running);
    assert!(segment.phase_label.is_none());
    assert_eq!(segment.wire_phase(), "running");
    assert_eq!(segment.started_at, 0);
    assert!(segment.focus.is_empty());
    let action = NarrativeAction::from_json(r#"{"id":"a","kind":"nope","status":"nope"}"#).unwrap();
    assert_eq!(action.kind, NarrativeActionKind::Tool);
    assert_eq!(action.status, NarrativeActionStatus::Done);
    assert!(action.kind_label.is_none());
    assert!(action.status_label.is_none());
    assert_eq!(action.wire_kind(), "tool");
    assert_eq!(action.wire_status(), "done");
    assert!(action.present_text.is_empty());
    assert!(!action.long_running);
    assert!(action.children.is_empty());
}

#[test]
fn decode_ignores_unknown_names_and_bad_payloads() {
    let data = parse_json("{}").unwrap();
    assert!(NarrativeReducer::decode("session.changed", &data).is_none());
    assert!(NarrativeReducer::decode("narrative.answer", &data).is_none());
    assert!(NarrativeReducer::decode("narrative.update", &data).is_none());
}

#[test]
fn snapshot_missing_revision_is_zero_and_borrows_session_only_when_empty() {
    let snapshot = SessionNarrativeSnapshot::from_json(r#"{"sessionId":"s"}"#).unwrap();
    assert_eq!(snapshot.revision, 0);
    assert!(snapshot.segments.is_empty());
    assert!(snapshot.active_answer.is_none());
}

fn answer(
    session_id: &str,
    segment_id: &str,
    delta: &str,
    full: bool,
    final_flag: bool,
) -> NarrativeAnswerEvent {
    NarrativeAnswerEvent {
        session_id: session_id.into(),
        segment_id: segment_id.into(),
        turn: None,
        delta: delta.into(),
        full,
        r#final: final_flag,
    }
}

fn read_row(
    id: &str,
    status: NarrativeActionStatus,
    started: i64,
    ended: Option<i64>,
) -> NarrativeAction {
    row(
        id,
        status,
        started,
        ended,
        "AppModel.swift",
        NarrativeActionKind::Read,
        None,
    )
}

fn row(
    id: &str,
    status: NarrativeActionStatus,
    started: i64,
    ended: Option<i64>,
    target: &str,
    kind: NarrativeActionKind,
    delegation: Option<DelegationTarget>,
) -> NarrativeAction {
    NarrativeAction {
        id: id.into(),
        kind,
        kind_label: None,
        status,
        status_label: None,
        present_text: format!("正在分析 {target}"),
        past_text: format!("已分析 {target}"),
        target: Some(target.into()),
        file_path: None,
        file_ext: Some("swift".into()),
        line_range: None,
        added_lines: None,
        deleted_lines: None,
        started_at: Some(started),
        ended_at: ended,
        long_running: false,
        delegation,
        children: Vec::new(),
    }
}

fn segment(
    id: &str,
    phase: NarrativePhase,
    turn: Option<i64>,
    anchor: Option<i64>,
    items: Vec<NarrativeAction>,
) -> TurnNarrativeSegment {
    TurnNarrativeSegment {
        segment_id: id.into(),
        turn,
        anchor_seq: anchor,
        phase,
        phase_label: None,
        focus: "正在查阅源代码".into(),
        summary: None,
        started_at: 1,
        ended_at: None,
        thinking: None,
        items,
    }
}

fn focused(
    id: &str,
    phase: NarrativePhase,
    focus: &str,
    anchor: Option<i64>,
) -> TurnNarrativeSegment {
    let mut segment = segment(id, phase, None, anchor, vec![]);
    segment.focus = focus.into();
    segment.started_at = 1_700_000_000_000;
    segment
}

fn claimed_segment(
    id: &str,
    turn: Option<i64>,
    phase: NarrativePhase,
    focus: &str,
    started_at: i64,
) -> TurnNarrativeSegment {
    TurnNarrativeSegment {
        segment_id: id.into(),
        turn,
        anchor_seq: None,
        phase,
        phase_label: None,
        focus: focus.into(),
        summary: None,
        started_at,
        ended_at: None,
        thinking: None,
        items: Vec::new(),
    }
}

fn live_segment(
    id: &str,
    turn: Option<i64>,
    anchor: Option<i64>,
    phase: NarrativePhase,
    focus: &str,
    started_at: i64,
    ended_at: Option<i64>,
) -> TurnNarrativeSegment {
    TurnNarrativeSegment {
        segment_id: id.into(),
        turn,
        anchor_seq: anchor,
        phase,
        phase_label: None,
        focus: focus.into(),
        summary: if phase == NarrativePhase::Completed {
            Some("完成".into())
        } else {
            None
        },
        started_at,
        ended_at,
        thinking: None,
        items: Vec::new(),
    }
}

fn narrative_state(session_id: &str, segments: Vec<TurnNarrativeSegment>) -> NarrativeState {
    NarrativeState {
        session_id: session_id.into(),
        revision: 0,
        segments,
        answers: std::collections::BTreeMap::new(),
        provenance: None,
    }
}

fn update(
    session_id: &str,
    revision: i64,
    segment: TurnNarrativeSegment,
    provenance: Option<DelegationProvenance>,
) -> NarrativeUpdateEvent {
    NarrativeUpdateEvent {
        session_id: session_id.into(),
        revision,
        segment,
        provenance,
    }
}

fn sample_provenance(
    delegation_id: &str,
    route: &str,
    caller_host_id: &str,
    caller_host_name: &str,
    caller_session_id: &str,
) -> DelegationProvenance {
    DelegationProvenance {
        delegation_id: delegation_id.into(),
        route: route.into(),
        caller_host_id: caller_host_id.into(),
        caller_host_name: caller_host_name.into(),
        caller_engine: "codex".into(),
        caller_session_id: caller_session_id.into(),
        caller_title: None,
        prompt_preview: None,
    }
}

fn message(id: &str, seq: Option<i64>, text: &str) -> AssistantContentEntry {
    AssistantContentEntry::Message {
        id: id.into(),
        seq,
        text: text.into(),
    }
}

fn item(id: &str, seq: Option<i64>, role: NarrativeTurnRole) -> NarrativeTurnLayoutItem {
    NarrativeTurnLayoutItem {
        id: id.into(),
        seq,
        role,
    }
}

fn layout(
    turn: Option<i64>,
    order_seq: Option<i64>,
    items: &[NarrativeTurnLayoutItem],
    segments: &[TurnNarrativeSegment],
    next_anchor_seq: Option<i64>,
) -> NarrativeTurnLayout {
    NarrativeFlow::layout_turn(&TurnLayoutInput {
        turn_number: turn,
        order_seq,
        items,
        segments,
        next_anchor_seq,
        claims_unanchored_tail: false,
        turn_started_at_ms: None,
        is_notice_only: false,
    })
}

fn row_labels(layout: &NarrativeTurnLayout) -> Vec<String> {
    layout
        .rows
        .iter()
        .map(|row| match row {
            NarrativeTurnRow::Item { id } => format!("item:{id}"),
            NarrativeTurnRow::Narrative { segment_ids, .. } => {
                format!("narrative:{}", segment_ids.join("+"))
            }
        })
        .collect()
}

fn row_ids(layout: &NarrativeTurnLayout) -> Vec<String> {
    layout
        .rows
        .iter()
        .map(|row| match row {
            NarrativeTurnRow::Item { id } | NarrativeTurnRow::Narrative { id, .. } => id.clone(),
        })
        .collect()
}

fn process_stays_above_answers(layout: &NarrativeTurnLayout) -> bool {
    let mut assistant_since_user = false;
    for row in &layout.rows {
        match row {
            NarrativeTurnRow::Item { id } if id.starts_with("user") => assistant_since_user = false,
            NarrativeTurnRow::Item { id } if id.starts_with("assistant") => {
                assistant_since_user = true
            }
            NarrativeTurnRow::Narrative { .. } if assistant_since_user => return false,
            _ => {}
        }
    }
    true
}

fn action_ids(actions: &[NarrativeAction]) -> Vec<&str> {
    actions.iter().map(|action| action.id.as_str()).collect()
}

fn segment_ids(segments: &[TurnNarrativeSegment]) -> Vec<&str> {
    segments
        .iter()
        .map(|segment| segment.segment_id.as_str())
        .collect()
}

fn names(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().copied().map(str::to_string).collect()
}
