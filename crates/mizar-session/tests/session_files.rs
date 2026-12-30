//! `SessionFilesTests` cases that decide the fold, not the page that draws it.

use std::collections::HashSet;

use mizar_narrative::{NarrativeAction, NarrativeActionKind, NarrativePhase, TurnNarrativeSegment};
use mizar_session::{
    aggregate_files, match_git_path, normalize_path, DeliveredFile, GitFileEntry, PreviewHistory,
    PreviewHistoryItem, PreviewKind, PreviewTarget, SessionTurn, PREVIEW_HISTORY_LIMIT,
    SEQ_PRECISION_LIMIT,
};

fn target(session_id: &str, path: &str, detail: Option<&str>) -> PreviewTarget {
    PreviewTarget {
        session_id: session_id.to_string(),
        host_id: "h".to_string(),
        path: path.to_string(),
        detail: detail.map(str::to_string),
    }
}

fn history_item(path: &str, at_ms: i64) -> PreviewHistoryItem {
    PreviewHistoryItem {
        target: target("s", path, None),
        viewed_at_ms: at_ms,
    }
}

fn turn(number: i64, files: Vec<DeliveredFile>) -> SessionTurn {
    SessionTurn {
        turn: Some(number),
        last_turn: None,
        files,
    }
}

fn delivered(path: &str, detail: Option<&str>) -> DeliveredFile {
    DeliveredFile {
        path: path.to_string(),
        detail: detail.map(str::to_string),
    }
}

fn action(
    kind: NarrativeActionKind,
    path: Option<&str>,
    target_name: Option<&str>,
    added: Option<i64>,
    deleted: Option<i64>,
    children: Vec<NarrativeAction>,
) -> NarrativeAction {
    NarrativeAction {
        id: "act".to_string(),
        kind,
        kind_label: None,
        status: mizar_narrative::NarrativeActionStatus::Done,
        status_label: None,
        present_text: String::new(),
        past_text: String::new(),
        target: target_name.map(str::to_string),
        file_path: path.map(str::to_string),
        file_ext: None,
        line_range: None,
        added_lines: added,
        deleted_lines: deleted,
        started_at: None,
        ended_at: None,
        long_running: false,
        delegation: None,
        children,
    }
}

fn edit(
    path: Option<&str>,
    target_name: Option<&str>,
    added: Option<i64>,
    deleted: Option<i64>,
    children: Vec<NarrativeAction>,
) -> NarrativeAction {
    action(
        NarrativeActionKind::Edit,
        path,
        target_name,
        added,
        deleted,
        children,
    )
}

fn segment(
    id: &str,
    turn_number: i64,
    anchor: i64,
    items: Vec<NarrativeAction>,
) -> TurnNarrativeSegment {
    TurnNarrativeSegment {
        segment_id: id.to_string(),
        turn: Some(turn_number),
        anchor_seq: Some(anchor),
        phase: NarrativePhase::Running,
        phase_label: None,
        focus: String::new(),
        summary: None,
        started_at: 0,
        ended_at: None,
        thinking: None,
        items,
    }
}

fn fold(segments: Vec<TurnNarrativeSegment>) -> Vec<TurnNarrativeSegment> {
    segments
}

#[test]
fn history_orders_newest_first_and_refreshes_a_duplicate_path() {
    let mut history = PreviewHistory::new();
    let opened = 1_700_000_000_000;
    let again = opened + 90_000;
    history.remember(target("s", "notes.md", None), opened);
    history.remember(target("s", "docs/a.md", Some("first")), opened + 10_000);
    history.remember(target("s", "./docs/a.md", Some("again")), again);
    history.remember(target("other", "elsewhere.md", None), opened);

    let list = history.list("s");
    assert_eq!(
        list.iter()
            .map(|item| item.target.path.as_str())
            .collect::<Vec<_>>(),
        vec!["./docs/a.md", "notes.md"]
    );
    assert_eq!(list[0].viewed_at_ms, again);
    assert_eq!(list[0].target.detail.as_deref(), Some("again"));
    assert_eq!(list[0].target.session_id, "s");
    assert_eq!(
        history.last("s").map(|item| item.path.as_str()),
        Some("./docs/a.md")
    );
    assert_eq!(
        history
            .list("other")
            .iter()
            .map(|item| item.target.path.as_str())
            .collect::<Vec<_>>(),
        vec!["elsewhere.md"]
    );
}

#[test]
fn older_timestamp_still_moves_to_the_front() {
    let mut history = PreviewHistory::new();
    history.remember(target("s", "new.md", None), 20);
    history.remember(target("s", "old.md", None), 1);
    assert_eq!(history.list("s")[0].target.path, "old.md");
    assert_eq!(history.list("s")[0].viewed_at_ms, 1);
}

#[test]
fn history_caps_at_fifty() {
    let mut history = PreviewHistory::new();
    for index in 0..51 {
        history.remember(
            target("s", &format!("f{index}.txt"), None),
            i64::from(index),
        );
    }
    let list = history.list("s");
    assert_eq!(list.len(), PREVIEW_HISTORY_LIMIT);
    assert_eq!(list.len(), 50);
    assert_eq!(
        list.first().map(|item| item.target.path.as_str()),
        Some("f50.txt")
    );
    assert_eq!(
        list.last().map(|item| item.target.path.as_str()),
        Some("f1.txt")
    );
    assert!(list.iter().all(|item| item.target.path != "f0.txt"));
}

#[test]
fn history_removes_one_item() {
    let mut history = PreviewHistory::new();
    history.remember(target("s", "a.md", None), 1);
    history.remember(target("s", "b.md", None), 2);
    history.remember(target("kept", "c.md", None), 3);
    let removed = history
        .list("s")
        .iter()
        .find(|item| item.target.path == "a.md")
        .unwrap()
        .id();

    assert!(history.remove(&removed, "s"));
    assert!(!history.remove("missing", "s"));

    assert_eq!(
        history
            .list("s")
            .iter()
            .map(|item| item.target.path.as_str())
            .collect::<Vec<_>>(),
        vec!["b.md"]
    );
    assert_eq!(
        history
            .list("kept")
            .iter()
            .map(|item| item.target.path.as_str())
            .collect::<Vec<_>>(),
        vec!["c.md"]
    );
}

#[test]
fn history_clears_one_session() {
    let mut history = PreviewHistory::new();
    history.remember(target("s", "a.md", None), 1);
    history.remember(target("s", "b.md", None), 2);
    history.remember(target("kept", "c.md", None), 3);

    history.clear("s");
    history.clear("missing");

    assert!(history.list("s").is_empty());
    assert!(history.last("s").is_none());
    assert_eq!(
        history.last("kept").map(|item| item.path.as_str()),
        Some("c.md")
    );

    history.forget("kept");
    assert!(history.last("kept").is_none());
    history.remember(target("s", "again.md", None), 4);
    history.forget_all();
    assert!(history.list("s").is_empty());
}

#[test]
fn normalizes_paths() {
    assert_eq!(normalize_path("  ././src/A.swift  ", None), "src/A.swift");
    assert_eq!(
        normalize_path("/repo/src/A.swift", Some("/repo/")),
        "src/A.swift"
    );
    assert_eq!(
        normalize_path("./repo/src/A.swift", Some("./repo")),
        "src/A.swift"
    );
    assert_eq!(normalize_path("/repo", Some("/repo")), "");
    assert_eq!(normalize_path("src/A.swift", None), "src/A.swift");
    assert_eq!(normalize_path("src/A.swift", Some("")), "src/A.swift");
    assert_eq!(normalize_path("src/A.swift", Some("   ")), "src/A.swift");
}

#[test]
fn merges_delivered_and_modified_without_duplicating_lines() {
    let nested = action(
        NarrativeActionKind::Group,
        None,
        None,
        None,
        None,
        vec![edit(
            Some("/repo/docs/report.md"),
            None,
            Some(5),
            Some(4),
            vec![],
        )],
    );
    let outer = action(
        NarrativeActionKind::Group,
        None,
        None,
        None,
        None,
        vec![
            edit(Some("docs/report.md"), None, Some(2), Some(1), vec![]),
            nested,
        ],
    );
    let snapshot = aggregate_files(
        &[turn(2, vec![delivered("./docs/report.md", Some("根因"))])],
        Some(&fold(vec![segment("seg-2", 2, 2, vec![outer])])),
        &[],
        &HashSet::new(),
        Some("/repo"),
        &[],
    );

    assert_eq!(snapshot.outputs.len(), 1);
    let file = &snapshot.outputs[0];
    assert_eq!(file.id, "docs/report.md");
    assert_eq!(file.path, "docs/report.md");
    assert_eq!(file.preview_path.as_deref(), Some("docs/report.md"));
    assert_eq!(file.file_name, "report.md");
    assert_eq!(file.directory.as_deref(), Some("docs"));
    assert_eq!(file.kind, PreviewKind::Markdown);
    assert!(file.kind.is_previewable());
    assert_eq!(file.kind.badge(), "MD");
    assert!(file.is_delivered());
    assert!(file.is_modified);
    assert!(!file.is_created);
    assert_eq!(file.added_lines, 7);
    assert_eq!(file.deleted_lines, 5);
    assert_eq!(file.detail(), Some("根因"));
    assert_eq!(file.latest_turn, Some(2));
    assert_eq!(snapshot.delivered_count(), 1);
    assert_eq!(snapshot.modified_count(), 1);
}

#[test]
fn orders_delivered_before_modified() {
    let narrative = fold(vec![
        segment(
            "early",
            3,
            3,
            vec![edit(
                Some("src/older.swift"),
                None,
                Some(1),
                Some(1),
                vec![],
            )],
        ),
        segment(
            "late",
            8,
            8,
            vec![action(
                NarrativeActionKind::Write,
                Some("src/newer.swift"),
                None,
                Some(4),
                Some(0),
                vec![],
            )],
        ),
    ]);
    let snapshot = aggregate_files(
        &[
            turn(1, vec![delivered("docs/old.md", Some("old"))]),
            turn(4, vec![delivered("docs/new.md", Some("new"))]),
        ],
        Some(&narrative),
        &[],
        &HashSet::new(),
        None,
        &[],
    );

    assert_eq!(
        snapshot
            .outputs
            .iter()
            .map(|file| file.id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "docs/new.md",
            "docs/old.md",
            "src/newer.swift",
            "src/older.swift"
        ]
    );
    assert!(snapshot.outputs[2].is_created);
    assert!(!snapshot.outputs[2].is_delivered());
    assert_eq!(snapshot.outputs[2].kind, PreviewKind::Source);
    assert!(snapshot.outputs[3].is_modified);
    assert_eq!(
        snapshot
            .delivered_outputs()
            .iter()
            .map(|file| file.id.as_str())
            .collect::<Vec<_>>(),
        vec!["docs/new.md", "docs/old.md"]
    );
    assert_eq!(
        snapshot
            .modified_outputs()
            .iter()
            .map(|file| file.id.as_str())
            .collect::<Vec<_>>(),
        vec!["src/newer.swift", "src/older.swift"]
    );
}

#[test]
fn same_turn_keeps_the_later_delivery_first() {
    let snapshot = aggregate_files(
        &[turn(
            1,
            vec![
                delivered("docs/old.md", Some("old")),
                delivered("docs/new.md", Some("new")),
            ],
        )],
        None,
        &[],
        &HashSet::new(),
        None,
        &[],
    );
    assert_eq!(
        snapshot
            .outputs
            .iter()
            .map(|file| file.id.as_str())
            .collect::<Vec<_>>(),
        vec!["docs/new.md", "docs/old.md"]
    );
}

#[test]
fn later_delivery_keeps_a_missing_detail() {
    let replaced = aggregate_files(
        &[
            turn(1, vec![delivered("docs/a.md", Some("kept"))]),
            turn(2, vec![delivered("./docs/a.md", Some("new"))]),
        ],
        None,
        &[],
        &HashSet::new(),
        None,
        &[],
    );
    assert_eq!(replaced.outputs.len(), 1);
    assert_eq!(replaced.outputs[0].detail(), Some("new"));
    assert_eq!(replaced.outputs[0].latest_turn, Some(2));

    let kept = aggregate_files(
        &[
            turn(1, vec![delivered("docs/a.md", Some("kept"))]),
            turn(2, vec![delivered("./docs/a.md", None)]),
        ],
        None,
        &[],
        &HashSet::new(),
        None,
        &[],
    );
    assert_eq!(kept.outputs.len(), 1);
    assert_eq!(kept.outputs[0].detail(), Some("kept"));
    assert_eq!(
        kept.outputs[0].delivered.as_ref().unwrap().path,
        "./docs/a.md"
    );
}

#[test]
fn last_turn_fills_a_missing_turn_number() {
    let snapshot = aggregate_files(
        &[SessionTurn {
            turn: None,
            last_turn: Some(4),
            files: vec![delivered("docs/chain.md", None)],
        }],
        None,
        &[],
        &HashSet::new(),
        None,
        &[],
    );
    assert_eq!(snapshot.outputs[0].latest_turn, Some(4));
}

#[test]
fn matches_a_basename_against_git_paths() {
    let unique = aggregate_files(
        &[],
        Some(&fold(vec![segment(
            "seg-1",
            1,
            1,
            vec![edit(None, Some("Widget.swift"), Some(2), Some(0), vec![])],
        )])),
        &[],
        &HashSet::new(),
        None,
        &["Modules/Widget.swift", "README.md"],
    );
    assert_eq!(unique.outputs.len(), 1);
    assert_eq!(unique.outputs[0].path, "Modules/Widget.swift");
    assert_eq!(
        unique.outputs[0].preview_path.as_deref(),
        Some("Modules/Widget.swift")
    );
    assert_eq!(unique.outputs[0].added_lines, 2);

    let ambiguous = aggregate_files(
        &[],
        Some(&fold(vec![segment(
            "seg-1",
            1,
            1,
            vec![edit(None, Some("Widget.swift"), Some(1), Some(0), vec![])],
        )])),
        &[],
        &HashSet::new(),
        None,
        &["A/Widget.swift", "B/Widget.swift"],
    );
    assert_eq!(ambiguous.outputs.len(), 1);
    assert_eq!(ambiguous.outputs[0].id, "name:Widget.swift");
    assert!(ambiguous.outputs[0].preview_path.is_none());
    assert_eq!(ambiguous.outputs[0].file_name, "Widget.swift");

    let rooted = aggregate_files(
        &[],
        Some(&fold(vec![segment(
            "seg-1",
            1,
            1,
            vec![edit(None, Some("Widget.swift"), Some(1), Some(0), vec![])],
        )])),
        &[],
        &HashSet::new(),
        Some("/repo"),
        &["/repo/Modules/Widget.swift"],
    );
    assert_eq!(rooted.outputs[0].path, "Modules/Widget.swift");
    assert_eq!(
        rooted.outputs[0].preview_path.as_deref(),
        Some("Modules/Widget.swift")
    );
}

#[test]
fn basename_matches_one_delivered_path_before_git() {
    let snapshot = aggregate_files(
        &[turn(
            1,
            vec![delivered("Modules/Widget.swift", Some("card"))],
        )],
        Some(&fold(vec![segment(
            "seg-1",
            2,
            2,
            vec![edit(None, Some("Widget.swift"), Some(3), Some(1), vec![])],
        )])),
        &[],
        &HashSet::new(),
        None,
        &["Other/Widget.swift"],
    );
    assert_eq!(snapshot.outputs.len(), 1);
    assert_eq!(snapshot.outputs[0].id, "Modules/Widget.swift");
    assert_eq!(snapshot.outputs[0].added_lines, 3);
    assert_eq!(snapshot.outputs[0].deleted_lines, 1);
    assert!(snapshot.outputs[0].is_delivered());
    assert!(snapshot.outputs[0].is_modified);
    assert_eq!(snapshot.outputs[0].detail(), Some("card"));
}

#[test]
fn nameless_write_uses_file_fallback() {
    let snapshot = aggregate_files(
        &[],
        Some(&fold(vec![segment(
            "seg",
            1,
            1,
            vec![action(
                NarrativeActionKind::Write,
                None,
                None,
                None,
                None,
                vec![],
            )],
        )])),
        &[],
        &HashSet::new(),
        None,
        &[],
    );
    assert_eq!(snapshot.outputs.len(), 1);
    assert_eq!(snapshot.outputs[0].id, "name:file");
    assert_eq!(snapshot.outputs[0].file_name, "file");
    assert!(snapshot.outputs[0].preview_path.is_none());
    assert!(snapshot.outputs[0].is_created);
    assert_eq!(snapshot.outputs[0].added_lines, 0);
    assert_eq!(snapshot.outputs[0].kind, PreviewKind::Other);
    assert!(!snapshot.outputs[0].kind.is_previewable());
}

#[test]
fn flags_cached_preview_history_without_capping_it() {
    let cached = history_item("a.md", 20);
    let missing = history_item("b.md", 10);
    let mut cached_ids = HashSet::new();
    cached_ids.insert(cached.id());
    let snapshot = aggregate_files(
        &[],
        None,
        &[cached.clone(), missing.clone()],
        &cached_ids,
        None,
        &[],
    );
    assert_eq!(
        snapshot
            .preview_history
            .iter()
            .map(|record| record.id())
            .collect::<Vec<_>>(),
        vec![cached.id(), missing.id()]
    );
    assert_eq!(
        snapshot
            .preview_history
            .iter()
            .map(|record| record.is_cached_offline)
            .collect::<Vec<_>>(),
        vec![true, false]
    );
    assert_eq!(snapshot.preview_count(), 2);
    assert!(snapshot.outputs.is_empty());

    let many: Vec<_> = (0..51)
        .map(|index| history_item(&format!("p{index}.txt"), index))
        .collect();
    let uncapped = aggregate_files(&[], None, &many, &HashSet::new(), None, &[]);
    assert_eq!(uncapped.preview_count(), 51);
}

#[test]
fn anchor_seq_orders_as_i64_past_the_f64_limit() {
    let limit = SEQ_PRECISION_LIMIT;
    let narrative = fold(vec![
        segment(
            "a",
            1,
            limit + 1,
            vec![action(
                NarrativeActionKind::Write,
                Some("a.swift"),
                None,
                Some(1),
                Some(0),
                vec![],
            )],
        ),
        segment(
            "b",
            1,
            limit,
            vec![action(
                NarrativeActionKind::Write,
                Some("b.swift"),
                None,
                Some(1),
                Some(0),
                vec![],
            )],
        ),
    ]);
    let snapshot = aggregate_files(&[], Some(&narrative), &[], &HashSet::new(), None, &[]);
    assert_eq!(
        snapshot
            .outputs
            .iter()
            .map(|file| file.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a.swift", "b.swift"]
    );
}

#[test]
fn matches_git_paths() {
    let entries = [
        GitFileEntry {
            path: "src/A.swift".to_string(),
            additions: 3,
            deletions: 1,
        },
        GitFileEntry {
            path: "lib/util.swift".to_string(),
            additions: 1,
            deletions: 0,
        },
        GitFileEntry {
            path: "src/lib/util.swift".to_string(),
            additions: 2,
            deletions: 2,
        },
    ];

    assert_eq!(
        match_git_path("/repo/src/A.swift", &entries, Some("/repo")).map(|entry| entry.additions),
        Some(3)
    );
    assert_eq!(
        match_git_path("./src/A.swift", &entries, None).map(|entry| entry.path.as_str()),
        Some("src/A.swift")
    );
    assert_eq!(
        match_git_path("/other/src/lib/util.swift", &entries, None)
            .map(|entry| entry.path.as_str()),
        Some("src/lib/util.swift")
    );
    assert!(match_git_path("missing.swift", &entries, None).is_none());

    let tied = [
        GitFileEntry {
            path: "src/A.swift".to_string(),
            additions: 0,
            deletions: 0,
        },
        GitFileEntry {
            path: "src/A.swift".to_string(),
            additions: 0,
            deletions: 0,
        },
    ];
    assert!(match_git_path("/work/src/A.swift", &tied, None).is_none());
}
