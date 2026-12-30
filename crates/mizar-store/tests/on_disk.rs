//! Round trips of the iOS 1.0.4 cache JSON, including OpenCode seq digits.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use mizar_store::{
    bundle_matching, bundles_matching, conversation_file_path, is_media_only_placeholder,
    load_conversation, load_preview_entry, load_sent_media_index, load_stash, oldest_bundle_index,
    preview_file_path, preview_meta_path, prompt_key, sent_media_file_path,
    sent_media_session_directory, stash_path, store_conversation, store_preview_entry,
    store_sent_media_index, store_stash, unexpired_stash, CachedConversation, ConversationItem,
    ConversationTurn, DelegationProvenance, DelegationTarget, DeliveredFile, MessageRole,
    NarrativeAction, NarrativeActionKind, NarrativeActionStatus, NarrativePhase, NarrativeThinking,
    PreviewCacheEntry, PreviewCacheKey, SentMediaBundle, SentMediaItem, SessionStatsFrame,
    StashedReplay, StoreError, StreamReplay, StreamReplayEntry, SwiftDate, TokenUsage,
    TurnNarrativeSegment, TurnTokenUsage, SEQ_PRECISION_LIMIT,
};

const OPENCODE_SEQ: i64 = 1_798_025_100_803_000_001;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("mizar-store-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn bare(synced_at: SwiftDate, delivered_seq: Option<i64>) -> CachedConversation {
    CachedConversation {
        session_id: "s".to_string(),
        items: Vec::new(),
        through_seq: None,
        synced_at,
        has_more: false,
        turns: None,
        oldest_seq: None,
        history_cursor: None,
        stats: None,
        delivered_seq,
        synced_updated_at: None,
        content_revision: None,
        narratives: None,
        provenance: None,
        seq_precision_fixed: None,
    }
}

fn reference(seconds: f64) -> SwiftDate {
    SwiftDate::from_reference_seconds(seconds).unwrap()
}

#[test]
fn swift_date_unix_epoch_is_seconds_since_2001() {
    let epoch = SwiftDate::from_unix_seconds(0.0).unwrap();
    assert_eq!(epoch.reference_seconds, -978_307_200.0);
    assert_eq!(epoch.unix_seconds(), 0.0);

    let json = bare(epoch, None).to_json().unwrap();
    assert!(
        json.contains("\"syncedAt\":-978307200"),
        "whole seconds must be digits, not a `.0` suffix: {json}"
    );
    assert!(!json.contains("-978307200.0"));
    let decoded = CachedConversation::from_json(&json).unwrap();
    assert_eq!(decoded.synced_at.unix_seconds(), 0.0);

    let half = reference(1.5);
    let entry = PreviewCacheEntry {
        byte_size: 4,
        modified_at: 100.25,
        stored_at: half,
        name: "note".to_string(),
    };
    let encoded = entry.to_json().unwrap();
    assert!(encoded.contains("\"storedAt\":1.5"), "{encoded}");
    assert!(encoded.contains("\"modifiedAt\":100.25"), "{encoded}");
    let back = PreviewCacheEntry::from_json(&encoded).unwrap();
    assert_eq!(back.stored_at.reference_seconds, 1.5);
    assert_eq!(back.modified_at, 100.25);

    let zero = bare(reference(0.0), None).to_json().unwrap();
    assert!(
        zero.contains("\"syncedAt\":0"),
        "reference instant must be the digit 0: {zero}"
    );
    assert!(!zero.contains("\"syncedAt\":0.0"), "{zero}");
}

#[test]
fn opencode_seq_round_trips_in_conversation_cache() {
    let at = reference(0.0);
    let conversation = CachedConversation {
        session_id: "session/1".to_string(),
        items: vec![ConversationItem::Message {
            id: format!("seq-{OPENCODE_SEQ}"),
            role: MessageRole::User,
            text: "hello".to_string(),
            at,
        }],
        through_seq: Some(OPENCODE_SEQ),
        synced_at: SwiftDate::from_unix_seconds(0.0).unwrap(),
        has_more: false,
        turns: Some(vec![ConversationTurn {
            turn: Some(3),
            last_turn: Some(3),
            prompts: vec![ConversationItem::Message {
                id: format!("seq-{OPENCODE_SEQ}"),
                role: MessageRole::User,
                text: "hello".to_string(),
                at,
            }],
            steps: vec![ConversationItem::Failure {
                id: "fail".to_string(),
                message: "stopped".to_string(),
                at,
            }],
            step_count: Some(1),
            started_at: Some(at),
            ended_at: None,
            ended_reason: None,
            end_inferred: None,
            first_seq: Some(OPENCODE_SEQ),
            end_seq: Some(OPENCODE_SEQ),
            token_usage: Some(TurnTokenUsage { total_tokens: 10 }),
            branch_unavailable: Some(false),
            deliverables: Some(vec![DeliveredFile {
                path: "notes/report.md".to_string(),
                detail: Some("the report".to_string()),
            }]),
        }]),
        oldest_seq: Some(OPENCODE_SEQ),
        history_cursor: Some(OPENCODE_SEQ),
        stats: Some(SessionStatsFrame {
            token_usage: Some(TokenUsage {
                uncached_input_tokens: 1,
                output_tokens: 2,
                cache_read_tokens: 3,
                cache_write_tokens: 4,
                billed_input_tokens: 8,
            }),
            cache_hit: None,
            context: None,
            stats: None,
            model: None,
            permission_preset: None,
            title: Some("title".to_string()),
        }),
        delivered_seq: Some(OPENCODE_SEQ),
        synced_updated_at: Some(100.25),
        content_revision: Some("rev-1".to_string()),
        narratives: Some(vec![TurnNarrativeSegment {
            segment_id: "seg".to_string(),
            turn: Some(3),
            anchor_seq: Some(OPENCODE_SEQ),
            phase: NarrativePhase::Running,
            phase_label: None,
            focus: "查阅".to_string(),
            summary: None,
            started_at: 1,
            ended_at: None,
            thinking: Some(NarrativeThinking {
                active: true,
                started_at: Some(1),
                elapsed_ms: None,
            }),
            items: vec![NarrativeAction {
                id: "act".to_string(),
                kind: NarrativeActionKind::Read,
                kind_label: None,
                status: NarrativeActionStatus::Done,
                status_label: None,
                present_text: "reading".to_string(),
                past_text: "read".to_string(),
                target: Some("report.md".to_string()),
                file_path: None,
                file_ext: None,
                line_range: None,
                added_lines: None,
                deleted_lines: None,
                started_at: Some(1),
                ended_at: None,
                long_running: false,
                delegation: Some(DelegationTarget {
                    delegation_id: "d".to_string(),
                    route: "local".to_string(),
                    target_host_id: None,
                    target_host_name: "this phone".to_string(),
                    target_engine: "dsh".to_string(),
                    target_session_id: "child".to_string(),
                    archived: false,
                }),
                children: Vec::new(),
            }],
        }]),
        provenance: Some(DelegationProvenance {
            delegation_id: "d".to_string(),
            route: "local".to_string(),
            caller_host_id: "host".to_string(),
            caller_host_name: "desktop".to_string(),
            caller_engine: "dsh".to_string(),
            caller_session_id: "parent".to_string(),
            caller_title: None,
            prompt_preview: Some("do it".to_string()),
        }),
        seq_precision_fixed: Some(true),
    };

    let json = conversation.to_json().unwrap();
    assert!(
        json.contains("\"deliveredSeq\":1798025100803000001"),
        "{json}"
    );
    assert!(json.contains("\"throughSeq\":1798025100803000001"));
    assert!(json.contains("\"oldestSeq\":1798025100803000001"));
    assert!(json.contains("\"historyCursor\":1798025100803000001"));
    assert!(json.contains("\"firstSeq\":1798025100803000001"));
    assert!(json.contains("\"endSeq\":1798025100803000001"));
    assert!(json.contains("\"anchorSeq\":1798025100803000001"));
    assert!(!json.contains("1.798025100803"));
    assert!(!json.contains("e+"));
    assert!(!json.contains("E+"));
    assert!(json.contains("\"description\":\"the report\""));
    assert!(!json.contains("seqPrecisionFixed\":null"));

    let decoded = CachedConversation::from_json(&json).unwrap();
    assert_eq!(decoded, conversation);
    assert!(!decoded.needs_seq_precision_repair());
}

#[test]
fn seq_precision_repair_matches_ios_rule() {
    let broken = CachedConversation::from_json(
        r#"{"sessionId":"s","items":[],"syncedAt":0,"hasMore":false,"deliveredSeq":1798016797914000128}"#,
    )
    .unwrap();
    assert_eq!(broken.seq_precision_fixed, None);
    assert!(broken.needs_seq_precision_repair());
    assert_eq!(broken.delivered_seq, Some(1_798_016_797_914_000_128));
    let rewritten = broken.to_json().unwrap();
    assert!(rewritten.contains("\"deliveredSeq\":1798016797914000128"));

    let mut marked = broken.clone();
    marked.seq_precision_fixed = Some(true);
    assert!(!marked.needs_seq_precision_repair());

    let mut flagged_false = broken.clone();
    flagged_false.seq_precision_fixed = Some(false);
    assert!(flagged_false.needs_seq_precision_repair());

    let mut on_the_line = bare(reference(0.0), Some(SEQ_PRECISION_LIMIT));
    assert!(!on_the_line.needs_seq_precision_repair());
    on_the_line.delivered_seq = Some(SEQ_PRECISION_LIMIT + 1);
    assert!(on_the_line.needs_seq_precision_repair());

    assert!(!bare(reference(0.0), Some(42)).needs_seq_precision_repair());
    assert!(!bare(reference(0.0), None).needs_seq_precision_repair());

    let exact_without_flag = bare(reference(0.0), Some(OPENCODE_SEQ));
    assert!(exact_without_flag.needs_seq_precision_repair());
}

#[test]
fn optional_fields_are_omitted_and_unknown_kind_is_kept() {
    let mut conversation = bare(reference(0.0), None);
    let json = conversation.to_json().unwrap();
    assert!(json.contains("\"items\":[]"));
    assert!(!json.contains("\"turns\""));
    assert!(!json.contains("\"deliveredSeq\""));
    assert!(!json.contains("\"seqPrecisionFixed\""));

    conversation.turns = Some(Vec::new());
    let with_turns = conversation.to_json().unwrap();
    assert!(with_turns.contains("\"turns\":[]"));

    let notice = r#"{"sessionId":"s","items":[
        {"id":"1","kind":"notice","text":"compacted","at":0},
        {"id":"2","kind":"plugin","text":"kept","at":1},
        {"id":"3","kind":"assistant","text":"answer","at":2},
        {"id":"4","kind":"system","text":"sys","at":3}
    ],"syncedAt":0,"hasMore":true}"#;
    let decoded = CachedConversation::from_json(notice).unwrap();
    assert!(decoded.has_more);
    match &decoded.items[1] {
        ConversationItem::Message {
            role: MessageRole::Other(kind),
            text,
            ..
        } => {
            assert_eq!(kind, "plugin");
            assert_eq!(text, "kept");
        }
        other => panic!("unexpected {other:?}"),
    }
    let again = decoded.to_json().unwrap();
    assert!(again.contains("\"kind\":\"plugin\""));
    let round = CachedConversation::from_json(&again).unwrap();
    assert_eq!(round.items, decoded.items);
}

#[test]
fn unknown_narrative_labels_stay_in_the_file() {
    let raw = r#"{"sessionId":"s","items":[],"syncedAt":0,"hasMore":false,"narratives":[{"segmentId":"seg","phase":"dreaming","focus":"","startedAt":0,"items":[{"id":"a","kind":"notice","status":"paused","presentText":"","pastText":"","longRunning":false,"children":[]}]}]}"#;
    let decoded = CachedConversation::from_json(raw).unwrap();
    let segment = &decoded.narratives.as_ref().unwrap()[0];
    assert_eq!(segment.phase, NarrativePhase::Running);
    assert_eq!(segment.phase_label.as_deref(), Some("dreaming"));
    assert_eq!(segment.wire_phase(), "dreaming");
    let action = &segment.items[0];
    assert_eq!(action.kind, NarrativeActionKind::Tool);
    assert_eq!(action.kind_label.as_deref(), Some("notice"));
    assert_eq!(action.status, NarrativeActionStatus::Done);
    assert_eq!(action.status_label.as_deref(), Some("paused"));
    assert_eq!(action.wire_kind(), "notice");
    assert_eq!(action.wire_status(), "paused");
    let again = decoded.to_json().unwrap();
    assert!(again.contains("\"phase\":\"dreaming\""), "{again}");
    assert!(again.contains("\"kind\":\"notice\""), "{again}");
    assert!(again.contains("\"status\":\"paused\""), "{again}");
    let round = CachedConversation::from_json(&again).unwrap();
    assert_eq!(round.narratives, decoded.narratives);
}

#[test]
fn integral_double_is_an_int_and_a_fraction_is_not() {
    let whole = CachedConversation::from_json(
        r#"{"sessionId":"s","items":[],"syncedAt":0,"hasMore":false,"throughSeq":1.0,"deliveredSeq":1.0}"#,
    )
    .unwrap();
    assert_eq!(whole.through_seq, Some(1));
    assert_eq!(whole.delivered_seq, Some(1));

    let fraction = CachedConversation::from_json(
        r#"{"sessionId":"s","items":[],"syncedAt":0,"hasMore":false,"deliveredSeq":1.5}"#,
    );
    assert!(matches!(fraction, Err(StoreError::Number("deliveredSeq"))));

    let negative = CachedConversation::from_json(
        r#"{"sessionId":"s","items":[],"syncedAt":0,"hasMore":false,"turns":[{"prompts":[],"steps":[],"tokenUsage":{"totalTokens":-1}}]}"#,
    );
    assert!(matches!(negative, Err(StoreError::Invalid("totalTokens"))));
}

#[test]
fn swift_slash_escape_and_missing_replay_defaults_decode() {
    let entry = PreviewCacheEntry::from_json(
        r#"{"byteSize":4,"modifiedAt":1.5,"storedAt":0,"name":"a\/b.txt"}"#,
    )
    .unwrap();
    assert_eq!(entry.name, "a/b.txt");
    assert_eq!(entry.modified_at, 1.5);

    let records = mizar_store::decode_stash(
        r#"[{"turn":1,"epoch":2,"replay":{"state":1,"interval":4},"endedAt":null,"createdAt":1798025100803000001,"storedAt":0,"hostId":"h","sessionId":"s","bundleId":"b"}]"#,
    )
    .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].created_at, OPENCODE_SEQ);
    assert_eq!(records[0].ended_at, None);
    assert_eq!(records[0].replay.state, 1);
    assert_eq!(records[0].replay.interval, 4);
    assert_eq!(records[0].replay.text_seq, 0);
    assert!(!records[0].replay.truncated);
    assert!(records[0].replay.entries.is_empty());
    let encoded = mizar_store::encode_stash(&records).unwrap();
    assert!(encoded.contains("\"createdAt\":1798025100803000001"));
    assert_eq!(mizar_store::decode_stash(&encoded).unwrap(), records);
}

#[test]
fn sent_media_index_matching_and_lru_choice() {
    assert_eq!(prompt_key("  hi \n"), "hi");
    assert!(is_media_only_placeholder(" \n\t"));
    assert!(!is_media_only_placeholder("x"));

    let earlier = bundle("a", "hi", 10.0);
    let later = bundle("a", "hi", 20.0);
    let spaced = bundle("a", " hi ", 30.0);
    let other = bundle("b", "hi", 5.0);
    let bundles = vec![earlier.clone(), later.clone(), spaced, other];

    assert!(bundles_matching(&bundles, "hi", "").is_empty());
    let matches = bundles_matching(&bundles, "  hi\n", "a");
    assert_eq!(matches.len(), 2);
    assert_eq!(matches[0].created_at, earlier.created_at);
    assert_eq!(
        bundle_matching(&bundles, "hi", "a", 0).map(|item| item.created_at),
        Some(later.created_at)
    );
    assert_eq!(
        bundle_matching(&bundles, "hi", "a", 1).map(|item| item.created_at),
        Some(earlier.created_at)
    );
    assert!(bundle_matching(&bundles, "hi", "a", 2).is_none());
    assert!(bundle_matching(&bundles, "hi", "a", -1).is_none());
    assert!(bundle_matching(&bundles, "hi", "missing", 0).is_none());
    assert!(bundles_matching(&bundles, "hi", "a")
        .iter()
        .all(|item| item.prompt_key == "hi"));

    assert_eq!(oldest_bundle_index(&bundles), Some(3));
    assert_eq!(oldest_bundle_index(&bundles[..2]), Some(0));
    let tied = vec![bundle("a", "hi", 5.0), bundle("a", "yo", 5.0)];
    assert_eq!(oldest_bundle_index(&tied), Some(0));

    let json = mizar_store::encode_sent_media_index(&bundles[..1]).unwrap();
    assert!(json.contains("\"createdAt\":10"));
    assert!(json.contains("\"promptKey\":\"hi\""));
    assert!(json.contains("\"pixelWidth\":100"));
    assert!(!json.contains("pixelHeight"));
    let decoded = mizar_store::decode_sent_media_index(&json).unwrap();
    assert_eq!(decoded, bundles[..1]);

    let bad = mizar_store::decode_sent_media_index(
        r#"[{"id":"not-a-uuid","sessionId":"a","promptKey":"hi","isMediaOnlyPlaceholder":false,"createdAt":0,"items":[]}]"#,
    );
    assert!(matches!(bad, Err(StoreError::Invalid("id"))));
}

#[test]
fn preview_and_stash_paths_match_ios_rules() {
    let key = PreviewCacheKey {
        host_id: "host/1".to_string(),
        session_id: "ses sion".to_string(),
        path: "notes/report.md".to_string(),
    };
    let root = Path::new("/cache");
    let file = preview_file_path(root, &key);
    assert_eq!(
        file,
        PathBuf::from("/cache/host_1/ses_sion/40d503bcbe30253f-report.md")
    );
    assert_eq!(
        preview_meta_path(&file),
        PathBuf::from("/cache/host_1/ses_sion/40d503bcbe30253f-report.md.meta.json")
    );

    let dots = PreviewCacheKey {
        host_id: "..".to_string(),
        session_id: "...".to_string(),
        path: "foo/..".to_string(),
    };
    let dotted = preview_file_path(root, &dots);
    let dotted_text = dotted.to_string_lossy();
    assert!(
        dotted_text.starts_with("/cache/file/file/"),
        "{dotted_text}"
    );
    assert!(dotted_text.ends_with("-file"), "{dotted_text}");

    assert_eq!(
        stash_path(root, "h/i", "s"),
        PathBuf::from("/cache/h_i/s.json")
    );
    assert_eq!(
        stash_path(root, "..", ""),
        PathBuf::from("/cache/unnamed/unnamed.json")
    );
    assert_eq!(
        conversation_file_path(root, "abc/def"),
        PathBuf::from("/cache/abc_def.json")
    );
    assert_eq!(
        sent_media_session_directory(root, "a.b/c"),
        PathBuf::from("/cache/a_002Eb_002Fc")
    );
    assert_eq!(
        sent_media_session_directory(root, ""),
        PathBuf::from("/cache/session")
    );
    assert_eq!(
        sent_media_session_directory(root, "😀"),
        PathBuf::from("/cache/_1F600")
    );
    assert_eq!(
        sent_media_file_path(root, "sess", "nested/../photo.jpg"),
        PathBuf::from("/cache/sess/photo.jpg")
    );
    assert_eq!(
        sent_media_file_path(root, "sess", ".."),
        PathBuf::from("/cache/sess/file")
    );
}

#[test]
fn stash_expiry_is_strict_and_does_not_drop_the_record() {
    let now = reference(100.0);
    let kept = record(90.1);
    let cutoff = record(90.0);
    let older = record(89.0);
    let records = vec![older.clone(), cutoff.clone(), kept.clone()];
    let live = unexpired_stash(&records, now, 10.0);
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].stored_at, kept.stored_at);
}

#[test]
fn file_round_trip_does_not_remove_siblings() {
    let scratch = Scratch::new();
    fs::write(scratch.path().join("keep.txt"), b"leave me").unwrap();

    let mut conversation = bare(
        SwiftDate::from_unix_seconds(0.0).unwrap(),
        Some(OPENCODE_SEQ),
    );
    conversation.session_id = "sess".to_string();
    conversation.seq_precision_fixed = Some(true);
    store_conversation(scratch.path(), &conversation).unwrap();
    let loaded = load_conversation(scratch.path(), "sess")
        .unwrap()
        .expect("stored");
    assert_eq!(loaded, conversation);
    assert_eq!(
        fs::read(scratch.path().join("keep.txt")).unwrap(),
        b"leave me"
    );
    assert_no_partial(scratch.path());
    assert!(load_conversation(scratch.path(), "missing")
        .unwrap()
        .is_none());
    fs::write(conversation_file_path(scratch.path(), "bad"), b"{").unwrap();
    assert!(load_conversation(scratch.path(), "bad").is_err());

    let bundle = bundle("sess", "hi", 10.0);
    store_sent_media_index(scratch.path(), std::slice::from_ref(&bundle)).unwrap();
    assert_eq!(load_sent_media_index(scratch.path()).unwrap(), vec![bundle]);

    let key = PreviewCacheKey {
        host_id: "host".to_string(),
        session_id: "sess".to_string(),
        path: "notes/report.md".to_string(),
    };
    let entry = PreviewCacheEntry {
        byte_size: 8,
        modified_at: 1.5,
        stored_at: reference(0.0),
        name: "report.md".to_string(),
    };
    store_preview_entry(scratch.path(), &key, &entry).unwrap();
    assert_eq!(
        load_preview_entry(scratch.path(), &key).unwrap().as_ref(),
        Some(&entry)
    );

    let stashed = record(50.0);
    store_stash(
        scratch.path(),
        "host",
        "sess",
        std::slice::from_ref(&stashed),
    )
    .unwrap();
    assert_eq!(
        load_stash(scratch.path(), "host", "sess").unwrap(),
        vec![stashed]
    );
    assert!(load_stash(scratch.path(), "host", "other")
        .unwrap()
        .is_empty());
    assert_eq!(
        fs::read(scratch.path().join("keep.txt")).unwrap(),
        b"leave me"
    );
    assert_no_partial(scratch.path());
}

fn assert_no_partial(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        assert!(!name.ends_with(".partial"), "{name}");
        if entry.path().is_dir() {
            assert_no_partial(&entry.path());
        }
    }
}

fn bundle(session_id: &str, prompt: &str, created: f64) -> SentMediaBundle {
    SentMediaBundle {
        id: "E621E1F8-C36C-495A-93FC-0C247A3E6E5F".to_string(),
        session_id: session_id.to_string(),
        prompt_key: prompt.to_string(),
        is_media_only_placeholder: false,
        created_at: reference(created),
        items: vec![SentMediaItem {
            id: "E621E1F8-C36C-495A-93FC-0C247A3E6E5F".to_string(),
            is_image: true,
            name: "photo.jpg".to_string(),
            media_type: "image/jpeg".to_string(),
            byte_size: 12,
            pixel_width: Some(100.0),
            pixel_height: None,
            display_file_name: Some("photo.jpg".to_string()),
            thumbnail_file_name: None,
        }],
    }
}

fn record(stored: f64) -> StashedReplay {
    StashedReplay {
        host_id: "h".to_string(),
        session_id: "s".to_string(),
        turn: 1,
        epoch: 2,
        replay: StreamReplay {
            session_id: None,
            turn: Some(1),
            state: 1,
            interval: 4,
            text_seq: 0,
            truncated: false,
            entries: vec![StreamReplayEntry {
                interval: 4,
                state: 5,
                text: "body".to_string(),
                r#final: false,
            }],
        },
        ended_at: None,
        bundle_id: "b".to_string(),
        created_at: 1_700_000_000_000,
        stored_at: reference(stored),
    }
}
