//! Ports of iOS `TurnStreamTests`. One test per rule.

use mizar_narrative::{
    Flags, SessionState, StateFrame, StreamBlock, StreamBlockKind, StreamReplay, StreamReplayEntry,
    TurnStream,
};

fn frame(
    state: SessionState,
    interval: u32,
    flag_bits: u8,
    text_seq: u32,
    text: &str,
) -> StateFrame {
    StateFrame {
        state,
        interval,
        text_seq,
        flags: Flags::new(flag_bits),
        text: text.to_string(),
    }
}

fn bytes(text: &str) -> u32 {
    u32::try_from(text.len()).unwrap_or(u32::MAX)
}

fn snap() -> u8 {
    Flags::SNAPSHOT | Flags::APPEND
}

#[test]
fn work_states_merge() {
    let mut stream = TurnStream::new();
    let c1 = stream.apply(&frame(SessionState::Thinking, 1, 0, 0, ""));
    let c2 = stream.apply(&frame(SessionState::Tool, 2, 0, 0, ""));
    let c3 = stream.apply(&frame(SessionState::Editing, 3, 0, 0, ""));
    let c4 = stream.apply(&frame(SessionState::Tool, 4, 0, 0, ""));
    assert!(c1 && c2 && c3 && c4);

    assert_eq!(stream.blocks.len(), 1);
    assert_eq!(stream.blocks[0].kind, StreamBlockKind::Status);
    assert_eq!(
        stream.blocks[0].states,
        vec![
            SessionState::Thinking,
            SessionState::Tool,
            SessionState::Editing,
            SessionState::Tool,
        ]
    );
    assert_eq!(stream.blocks[0].interval, 1);
    assert_eq!(stream.current, Some(SessionState::Tool));
    assert_eq!(stream.current_interval, Some(4));
    assert_eq!(stream.waiting, None);
}

#[test]
fn work_heartbeat_is_quiet() {
    let mut stream = TurnStream::new();
    let first = stream.apply(&frame(SessionState::Tool, 7, 0, 0, ""));
    let beat = stream.apply(&frame(SessionState::Tool, 7, Flags::HEARTBEAT, 0, ""));
    assert!(first);
    assert!(!beat);
    assert_eq!(stream.blocks.len(), 1);
    assert_eq!(stream.blocks[0].states, vec![SessionState::Tool]);
    let again = stream.apply(&frame(SessionState::Tool, 8, Flags::HEARTBEAT, 0, ""));
    assert!(!again);
    assert_eq!(stream.current_interval, Some(8));
}

#[test]
fn work_after_body_starts_a_new_block() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(
        SessionState::StreamNarration,
        1,
        snap(),
        0,
        "先看看",
    ));
    stream.apply(&frame(SessionState::Tool, 2, 0, 0, ""));
    assert_eq!(stream.blocks.len(), 2);
    assert_eq!(stream.blocks[0].kind, StreamBlockKind::Body);
    assert_eq!(stream.blocks[1].kind, StreamBlockKind::Status);
    assert_eq!(stream.blocks[1].states, vec![SessionState::Tool]);
}

#[test]
fn waiting_never_becomes_a_block() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Tool, 1, 0, 0, ""));

    let asked = stream.apply(&frame(SessionState::AwaitingApproval, 2, 0, 0, ""));
    assert!(asked);
    assert_eq!(stream.waiting, Some(SessionState::AwaitingApproval));
    assert_eq!(stream.blocks.len(), 1);
    assert_eq!(stream.blocks[0].kind, StreamBlockKind::Status);
    assert_eq!(stream.blocks[0].states, vec![SessionState::Tool]);

    let resumed = stream.apply(&frame(SessionState::Editing, 3, 0, 0, ""));
    assert!(resumed);
    assert_eq!(stream.waiting, None);
    assert_eq!(stream.blocks.len(), 1);
    assert_eq!(
        stream.blocks[0].states,
        vec![SessionState::Tool, SessionState::Editing]
    );
}

#[test]
fn waiting_cleared_by_body() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::AwaitingUser, 1, 0, 0, ""));
    assert_eq!(stream.waiting, Some(SessionState::AwaitingUser));

    let beat = stream.apply(&frame(
        SessionState::AwaitingUser,
        1,
        Flags::HEARTBEAT,
        0,
        "",
    ));
    assert!(!beat);
    assert_eq!(stream.waiting, Some(SessionState::AwaitingUser));

    let answered = stream.apply(&frame(SessionState::StreamFinal, 2, snap(), 0, "好"));
    assert!(answered);
    assert_eq!(stream.waiting, None);
    assert_eq!(stream.blocks.len(), 1);
    assert_eq!(stream.blocks[0].kind, StreamBlockKind::Body);
}

#[test]
fn body_snapshot_then_append() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Thinking, 1, 0, 0, ""));

    let opened = stream.apply(&frame(
        SessionState::StreamNarration,
        2,
        snap(),
        0,
        "第一段",
    ));
    assert!(opened);
    assert_eq!(stream.blocks.len(), 2);
    assert_eq!(stream.blocks[1].kind, StreamBlockKind::Body);
    assert_eq!(stream.blocks[1].text, "第一段");
    assert!(!stream.blocks[1].is_final);
    assert_eq!(stream.live_text(), "第一段");
    assert_eq!(stream.blocks[0].states, vec![SessionState::Thinking]);

    let grew = stream.apply(&frame(
        SessionState::StreamNarration,
        2,
        Flags::APPEND,
        bytes("第一段"),
        "第二段",
    ));
    assert!(grew);
    assert_eq!(stream.blocks.len(), 2);
    assert_eq!(stream.blocks[1].text, "第一段第二段");
    assert_eq!(stream.live_text(), "第一段第二段");

    let replaced = stream.apply(&frame(SessionState::StreamNarration, 2, snap(), 0, "重来"));
    assert!(replaced);
    assert_eq!(stream.blocks[1].text, "重来");
    assert_eq!(stream.blocks.len(), 2);
}

#[test]
fn final_promotes_identical_body() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(
        SessionState::StreamNarration,
        1,
        snap(),
        0,
        "结论：修好了",
    ));

    let promoted = stream.apply(&frame(
        SessionState::StreamFinal,
        2,
        snap(),
        0,
        "结论：修好了",
    ));
    assert!(promoted);
    assert_eq!(stream.blocks.len(), 1);
    assert_eq!(stream.blocks[0].text, "结论：修好了");
    assert!(stream.blocks[0].is_final);

    let grew = stream.apply(&frame(
        SessionState::StreamFinal,
        2,
        Flags::APPEND,
        bytes("结论：修好了"),
        "。",
    ));
    assert!(grew);
    assert_eq!(stream.blocks.len(), 1);
    assert_eq!(stream.blocks[0].text, "结论：修好了。");
}

#[test]
fn different_final_starts_a_new_block() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(
        SessionState::StreamNarration,
        1,
        snap(),
        0,
        "我先看看文件",
    ));

    let answered = stream.apply(&frame(SessionState::StreamFinal, 2, snap(), 0, "改好了"));
    assert!(answered);
    assert_eq!(stream.blocks.len(), 2);
    assert_eq!(stream.blocks[0].text, "我先看看文件");
    assert!(!stream.blocks[0].is_final);
    assert_eq!(stream.blocks[1].kind, StreamBlockKind::Body);
    assert_eq!(stream.blocks[1].text, "改好了");
    assert!(stream.blocks[1].is_final);
}

#[test]
fn final_flag_closes_the_answer() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::StreamFinal, 1, snap(), 0, "答案"));
    assert!(stream.blocks[0].is_final);
    let closing = stream.apply(&frame(SessionState::StreamFinal, 1, Flags::FINAL, 0, ""));
    assert!(!closing);

    let mut narration = TurnStream::new();
    narration.apply(&frame(SessionState::StreamNarration, 1, snap(), 0, "过程"));
    assert!(!narration.blocks[0].is_final);
    let closed = narration.apply(&frame(
        SessionState::StreamNarration,
        1,
        Flags::FINAL,
        0,
        "",
    ));
    assert!(closed);
    assert_eq!(narration.blocks.len(), 1);
    assert!(narration.blocks[0].is_final);
    assert_eq!(narration.blocks[0].text, "过程");
}

#[test]
fn empty_snapshot_waits() {
    let mut stream = TurnStream::new();
    let opened = stream.apply(&frame(SessionState::StreamFinal, 1, snap(), 0, ""));
    assert!(!opened);
    assert!(stream.blocks.is_empty());

    let filled = stream.apply(&frame(
        SessionState::StreamFinal,
        1,
        Flags::APPEND,
        0,
        "答案",
    ));
    assert!(filled);
    assert_eq!(stream.blocks.len(), 1);
    assert_eq!(stream.blocks[0].text, "答案");
    assert!(stream.blocks[0].is_final);
}

#[test]
fn empty_begin_then_final_snapshot_promotes() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Thinking, 1, 0, 0, ""));
    stream.apply(&frame(SessionState::StreamNarration, 2, snap(), 0, "答案"));

    stream.apply(&frame(SessionState::StreamFinal, 3, snap(), 0, ""));
    assert_eq!(
        stream
            .blocks
            .iter()
            .filter(|block| block.kind == StreamBlockKind::Body)
            .count(),
        1
    );

    stream.apply(&frame(SessionState::StreamFinal, 3, snap(), 0, "答案"));
    assert_eq!(
        stream
            .blocks
            .iter()
            .filter(|block| block.kind == StreamBlockKind::Body)
            .count(),
        1
    );
    assert!(stream.blocks.last().is_some_and(|block| block.is_final));
}

#[test]
fn concatenated_final_snapshot_promotes() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(
        SessionState::StreamNarration,
        1,
        snap(),
        0,
        "先看。",
    ));
    stream.apply(&frame(SessionState::Tool, 2, 0, 0, ""));
    stream.apply(&frame(
        SessionState::StreamNarration,
        3,
        snap(),
        0,
        "改好了。",
    ));

    stream.apply(&frame(
        SessionState::StreamFinal,
        4,
        snap(),
        0,
        "先看。改好了。",
    ));
    assert_eq!(
        stream
            .blocks
            .iter()
            .filter(|block| block.kind == StreamBlockKind::Body)
            .count(),
        2
    );
    assert!(stream.blocks.last().is_some_and(|block| block.is_final));
    assert_eq!(
        stream.blocks.last().map(|block| block.text.as_str()),
        Some("改好了。")
    );
}

#[test]
fn terminal_state_ends() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Tool, 1, 0, 0, ""));
    stream.apply(&frame(SessionState::StreamFinal, 2, snap(), 0, "做完了"));

    stream.apply(&frame(SessionState::AwaitingApproval, 3, 0, 0, ""));
    let ended = stream.apply(&frame(SessionState::Completed, 4, 0, 0, ""));
    assert!(ended);
    assert!(stream.finished);
    assert_eq!(stream.end_state, Some(SessionState::Completed));
    assert_eq!(stream.waiting, None);
    assert_eq!(stream.blocks.len(), 2);
    assert_eq!(stream.live_text(), "");

    let beat = stream.apply(&frame(SessionState::Completed, 4, Flags::HEARTBEAT, 0, ""));
    assert!(!beat);
    assert!(stream.finished);
}

#[test]
fn resuming_after_an_ending() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(
        SessionState::StreamFinal,
        1,
        snap(),
        0,
        "第一段交代",
    ));
    stream.apply(&frame(SessionState::Completed, 2, 0, 0, ""));
    assert!(stream.finished);

    let resumed = stream.apply(&frame(SessionState::Thinking, 3, 0, 0, ""));
    assert!(resumed);
    assert!(!stream.finished);
    assert_eq!(stream.end_state, None);
    assert_eq!(stream.blocks.len(), 2);
    assert_eq!(stream.blocks[1].kind, StreamBlockKind::Status);
}

#[test]
fn other_endings() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Failed, 1, 0, 0, ""));
    assert!(stream.finished);
    assert_eq!(stream.end_state, Some(SessionState::Failed));

    stream.apply(&frame(SessionState::Thinking, 2, 0, 0, ""));
    stream.apply(&frame(SessionState::Paused, 3, 0, 0, ""));
    assert!(stream.finished);
    assert_eq!(stream.end_state, Some(SessionState::Paused));
}

#[test]
fn stale_interval_is_dropped() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Tool, 5, 0, 0, ""));
    let before = stream.clone();

    let late = stream.apply(&frame(SessionState::Thinking, 4, 0, 0, ""));
    let older = stream.apply(&frame(SessionState::StreamFinal, 0, snap(), 0, "旧"));
    assert!(!late);
    assert!(!older);
    assert_eq!(stream, before);
    assert_eq!(stream.blocks[0].states, vec![SessionState::Tool]);
}

#[test]
fn discontinuous_append_is_dropped() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::StreamFinal, 1, snap(), 0, "abc"));
    assert_eq!(stream.blocks[0].text, "abc");

    let dropped = stream.apply(&frame(SessionState::StreamFinal, 1, Flags::APPEND, 10, "X"));
    assert!(!dropped);
    assert_eq!(stream.blocks[0].text, "abc");

    let repaired = stream.apply(&frame(SessionState::StreamFinal, 1, snap(), 0, "abcdef"));
    assert!(repaired);
    assert_eq!(stream.blocks[0].text, "abcdef");
    let resumed = stream.apply(&frame(SessionState::StreamFinal, 1, Flags::APPEND, 6, "g"));
    assert!(resumed);
    assert_eq!(stream.blocks[0].text, "abcdefg");

    let mut fresh = TurnStream::new();
    let orphan = fresh.apply(&frame(
        SessionState::StreamNarration,
        1,
        Flags::APPEND,
        5,
        "半句",
    ));
    assert!(!orphan);
    assert!(fresh.blocks.is_empty());
}

#[test]
fn idle_and_unknown_are_ignored() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Tool, 1, 0, 0, ""));
    let before = stream.clone();

    let idle = stream.apply(&frame(SessionState::Idle, 2, 0, 0, ""));
    // `StateFrame` cannot carry a code outside 0–15. 255 is Swift's `.unknown`.
    let unknown = stream.apply_code(255, 3, 0, Flags::new(0), "");
    assert!(!idle);
    assert!(!unknown);
    assert_eq!(stream, before);
}

#[test]
fn replace_with_replay() {
    let replay = StreamReplay {
        session_id: Some("s-1".to_string()),
        turn: Some(4),
        state: SessionState::StreamFinal.code(),
        interval: 3,
        text_seq: bytes("答案。"),
        truncated: true,
        entries: vec![
            StreamReplayEntry {
                interval: 1,
                state: SessionState::Thinking.code(),
                text: String::new(),
                r#final: false,
            },
            StreamReplayEntry {
                interval: 2,
                state: SessionState::Tool.code(),
                text: String::new(),
                r#final: false,
            },
            StreamReplayEntry {
                interval: 3,
                state: SessionState::StreamFinal.code(),
                text: "答案".to_string(),
                r#final: false,
            },
            StreamReplayEntry {
                interval: 3,
                state: SessionState::StreamFinal.code(),
                text: "。".to_string(),
                r#final: true,
            },
        ],
    };

    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Tool, 9, 0, 0, ""));
    stream.mark_disconnected();
    stream.replace(&replay);

    assert_eq!(stream.turn, Some(4));
    assert!(stream.truncated);
    assert!(!stream.disconnected);
    assert_eq!(stream.current, Some(SessionState::StreamFinal));
    assert_eq!(stream.current_interval, Some(3));
    assert_eq!(stream.blocks.len(), 2);
    assert_eq!(stream.blocks[0].kind, StreamBlockKind::Status);
    assert_eq!(
        stream.blocks[0].states,
        vec![SessionState::Thinking, SessionState::Tool]
    );
    assert_eq!(stream.blocks[1].kind, StreamBlockKind::Body);
    assert_eq!(stream.blocks[1].text, "答案。");
    assert!(stream.blocks[1].is_final);
    assert_eq!(stream.live_text(), "答案。");
}

#[test]
fn live_continues_after_replay() {
    let replay = StreamReplay {
        session_id: None,
        turn: None,
        state: SessionState::StreamFinal.code(),
        interval: 5,
        text_seq: bytes("abc"),
        truncated: false,
        entries: vec![StreamReplayEntry {
            interval: 5,
            state: SessionState::StreamFinal.code(),
            text: "abc".to_string(),
            r#final: false,
        }],
    };
    let mut stream = TurnStream::new();
    stream.replace(&replay);

    let continued = stream.apply(&frame(
        SessionState::StreamFinal,
        5,
        Flags::APPEND,
        bytes("abc"),
        "def",
    ));
    assert!(continued);
    assert_eq!(stream.blocks[0].text, "abcdef");
}

#[test]
fn replay_carries_the_ending() {
    let replay = StreamReplay {
        session_id: None,
        turn: Some(2),
        state: SessionState::Failed.code(),
        interval: 2,
        text_seq: 0,
        truncated: false,
        entries: vec![
            StreamReplayEntry {
                interval: 1,
                state: SessionState::Tool.code(),
                text: String::new(),
                r#final: false,
            },
            StreamReplayEntry {
                interval: 2,
                state: SessionState::Failed.code(),
                text: String::new(),
                r#final: false,
            },
        ],
    };
    let mut stream = TurnStream::new();
    stream.replace(&replay);

    assert!(stream.finished);
    assert_eq!(stream.end_state, Some(SessionState::Failed));
    assert_eq!(stream.blocks.len(), 1);
    assert_eq!(stream.live_text(), "");
    assert_eq!(stream.waiting, None);
}

#[test]
fn empty_replay() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Tool, 3, 0, 0, ""));
    stream.replace(&StreamReplay {
        session_id: Some("s-9".to_string()),
        turn: Some(7),
        state: SessionState::Idle.code(),
        interval: 0,
        text_seq: 0,
        truncated: false,
        entries: Vec::new(),
    });

    assert!(stream.blocks.is_empty());
    assert_eq!(stream.turn, Some(7));
    assert_eq!(stream.current, Some(SessionState::Idle));
    assert!(!stream.finished);
    assert!(!stream.truncated);
}

#[test]
fn disconnect_and_reconnect() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Tool, 1, 0, 0, ""));
    stream.apply(&frame(
        SessionState::StreamFinal,
        2,
        snap(),
        0,
        "说完这句就断",
    ));

    assert!(!stream.disconnected);
    stream.mark_disconnected();
    assert!(stream.disconnected);
    assert_eq!(stream.blocks.len(), 2);
    assert_eq!(stream.blocks[1].text, "说完这句就断");

    stream.mark_reconnected();
    assert!(!stream.disconnected);
    assert_eq!(stream.blocks.len(), 2);
}

#[test]
fn begin_turn_clears() {
    let mut stream = TurnStream::new();
    stream.apply(&frame(SessionState::Tool, 1, 0, 0, ""));
    stream.apply(&frame(SessionState::StreamFinal, 2, snap(), 0, "上一轮"));
    stream.apply(&frame(SessionState::Completed, 3, 0, 0, ""));
    stream.mark_disconnected();

    stream.begin_turn(Some(7));
    assert_eq!(stream.turn, Some(7));
    assert!(stream.blocks.is_empty());
    assert_eq!(stream.current, None);
    assert_eq!(stream.current_interval, None);
    assert_eq!(stream.waiting, None);
    assert!(!stream.finished);
    assert_eq!(stream.end_state, None);
    assert!(!stream.truncated);
    assert_eq!(stream.live_text(), "");

    let first = stream.apply(&frame(SessionState::Thinking, 1, 0, 0, ""));
    assert!(first);
    assert_eq!(stream.blocks.len(), 1);

    stream.begin_turn(None);
    assert_eq!(stream.turn, Some(7));
    stream.begin_turn(Some(8));
    assert_eq!(stream.turn, Some(8));
}

#[test]
fn block_cap() {
    let mut stream = TurnStream::new();
    let mut interval = 1u32;
    for index in 0..130 {
        stream.apply(&frame(SessionState::Thinking, interval, 0, 0, ""));
        interval += 1;
        let text = format!("第{index}段");
        stream.apply(&frame(
            SessionState::StreamNarration,
            interval,
            snap(),
            0,
            &text,
        ));
        interval += 1;
    }

    assert_eq!(stream.blocks.len(), TurnStream::MAX_BLOCKS);
    assert!(stream.truncated);
    assert_eq!(
        stream.blocks.last().map(|block| block.kind),
        Some(StreamBlockKind::Body)
    );
    assert_eq!(
        stream.blocks.last().map(|block| block.text.as_str()),
        Some("第129段")
    );
    assert_eq!(stream.live_text(), "第129段");
    assert_eq!(
        stream.blocks.first().map(|block| block.kind),
        Some(StreamBlockKind::Status)
    );
}

#[test]
fn below_the_cap() {
    let mut stream = TurnStream::new();
    let mut interval = 1u32;
    for index in 0..3 {
        stream.apply(&frame(SessionState::Thinking, interval, 0, 0, ""));
        interval += 1;
        let text = format!("第{index}段");
        stream.apply(&frame(
            SessionState::StreamNarration,
            interval,
            snap(),
            0,
            &text,
        ));
        interval += 1;
    }
    assert_eq!(stream.blocks.len(), 6);
    assert!(!stream.truncated);
}

#[test]
fn live_text_rules() {
    let mut stream = TurnStream::new();
    assert_eq!(stream.live_text(), "");

    stream.apply(&frame(SessionState::Thinking, 1, 0, 0, ""));
    assert_eq!(stream.live_text(), "");

    stream.apply(&frame(SessionState::StreamNarration, 2, snap(), 0, "写着"));
    assert_eq!(stream.live_text(), "写着");

    stream.apply(&frame(SessionState::Tool, 3, 0, 0, ""));
    assert_eq!(stream.live_text(), "");

    stream.apply(&frame(SessionState::Completed, 4, 0, 0, ""));
    assert_eq!(stream.live_text(), "");
}

#[test]
fn codable_round_trip() {
    let block = StreamBlock {
        id: 3,
        interval: 12,
        kind: StreamBlockKind::Status,
        states: vec![SessionState::Thinking, SessionState::Tool],
        text: "说明".to_string(),
        is_final: true,
    };
    let decoded = StreamBlock::from_json(&block.to_json()).expect("block round trip");
    assert_eq!(decoded, block);
    assert_eq!(
        decoded.states,
        vec![SessionState::Thinking, SessionState::Tool]
    );

    let replay = StreamReplay {
        session_id: Some("s".to_string()),
        turn: Some(1),
        state: 6,
        interval: 2,
        text_seq: 4,
        truncated: true,
        entries: vec![StreamReplayEntry {
            interval: 2,
            state: 6,
            text: "x".to_string(),
            r#final: true,
        }],
    };
    let replay_back = StreamReplay::from_json(&replay.to_json()).expect("replay round trip");
    assert_eq!(replay_back, replay);
}

#[test]
fn lenient_replay_decoding() {
    let replay = StreamReplay::from_json(r#"{"state": 6, "interval": 4}"#).expect("minimal replay");
    assert_eq!(replay.session_id, None);
    assert_eq!(replay.turn, None);
    assert_eq!(replay.text_seq, 0);
    assert!(!replay.truncated);
    assert!(replay.entries.is_empty());

    let with_entries = StreamReplay::from_json(
        r#"{"state": 6, "interval": 4, "entries": [{"interval": 4, "state": 1}]}"#,
    )
    .expect("entry defaults");
    assert_eq!(
        with_entries.entries,
        vec![StreamReplayEntry {
            interval: 4,
            state: 1,
            text: String::new(),
            r#final: false,
        }]
    );
}

#[test]
fn equality_is_about_content() {
    let mut live = TurnStream::new();
    live.apply(&frame(SessionState::Thinking, 1, 0, 0, ""));
    live.apply(&frame(SessionState::StreamFinal, 2, snap(), 0, "答案"));

    let mut replayed = TurnStream::new();
    replayed.replace(&StreamReplay {
        session_id: None,
        turn: None,
        state: SessionState::StreamFinal.code(),
        interval: 2,
        text_seq: bytes("答案"),
        truncated: false,
        entries: vec![
            StreamReplayEntry {
                interval: 1,
                state: SessionState::Thinking.code(),
                text: String::new(),
                r#final: false,
            },
            StreamReplayEntry {
                interval: 2,
                state: SessionState::StreamFinal.code(),
                text: "答案".to_string(),
                r#final: false,
            },
        ],
    });
    assert_eq!(live, replayed);
}
