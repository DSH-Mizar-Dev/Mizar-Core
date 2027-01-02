//! Session file aggregation bridge for `MizarKit`.
//!
//! The folding rules live in `mizar-session`; this converts the JSON shapes the
//! Swift shell already holds.

use std::collections::BTreeMap;

use mizar_protocol::{parse_json, JsonValue};
use mizar_session::{
    aggregate_files, history_is_current, match_git_path, needs_seq_precision_repair,
    normalize_path, CachedHistory, DeliveredFile, GitFileEntry, MessagesCursor, PreviewKind,
    SessionTurn,
};

fn object(value: &JsonValue) -> Result<&BTreeMap<String, JsonValue>, ()> {
    match value {
        JsonValue::Object(map) => Ok(map),
        _ => Err(()),
    }
}

fn string(map: &BTreeMap<String, JsonValue>, key: &'static str) -> Result<String, ()> {
    match map.get(key) {
        Some(JsonValue::String(text)) => Ok(text.clone()),
        _ => Err(()),
    }
}

fn opt_string(map: &BTreeMap<String, JsonValue>, key: &str) -> Option<String> {
    match map.get(key) {
        Some(JsonValue::String(text)) => Some(text.clone()),
        _ => None,
    }
}

fn opt_i64(map: &BTreeMap<String, JsonValue>, key: &str) -> Option<i64> {
    match map.get(key) {
        Some(JsonValue::Integer(value)) => Some(*value),
        _ => None,
    }
}

fn str_array(text: &str) -> Result<Vec<String>, ()> {
    let root = parse_json(text).map_err(|_| ())?;
    match root {
        JsonValue::Array(items) => items
            .iter()
            .map(|value| match value {
                JsonValue::String(text) => Ok(text.clone()),
                _ => Err(()),
            })
            .collect(),
        _ => Err(()),
    }
}

/// Path normalization shared with the shell.
pub(crate) fn normalize(raw: &str, workspace_root: Option<&str>) -> String {
    normalize_path(raw, workspace_root)
}

/// Index of the git entry a preview path names, or `-1`.
pub(crate) fn match_git_index(
    preview_path: &str,
    entries_json: &str,
    workspace_root: Option<&str>,
) -> Result<i64, ()> {
    let paths = str_array(entries_json)?;
    let entries: Vec<GitFileEntry> = paths
        .iter()
        .map(|path| GitFileEntry {
            path: path.clone(),
            additions: 0,
            deletions: 0,
        })
        .collect();
    Ok(match_git_path(preview_path, &entries, workspace_root)
        .and_then(|matched| entries.iter().position(|entry| entry == matched))
        .map(|index| index as i64)
        .unwrap_or(-1))
}

fn preview_kind_wire(kind: PreviewKind) -> &'static str {
    match kind {
        PreviewKind::Markdown => "markdown",
        PreviewKind::Pdf => "pdf",
        PreviewKind::Word => "word",
        PreviewKind::Source => "source",
        PreviewKind::Image => "image",
        PreviewKind::Other => "other",
    }
}

/// Aggregated outputs as JSON. Preview history stays in the shell.
pub(crate) fn aggregate_outputs_json(
    turns_json: &str,
    narrative_json: &str,
    workspace_root: Option<&str>,
    git_paths_json: &str,
) -> Result<String, ()> {
    let turns_root = parse_json(turns_json).map_err(|_| ())?;
    let JsonValue::Array(turn_items) = turns_root else {
        return Err(());
    };
    let mut turns = Vec::with_capacity(turn_items.len());
    for item in &turn_items {
        let map = object(item)?;
        let files = match map.get("files") {
            Some(JsonValue::Array(files)) => files
                .iter()
                .map(|value| {
                    let map = object(value)?;
                    Ok(DeliveredFile {
                        path: string(map, "path")?,
                        detail: opt_string(map, "detail"),
                    })
                })
                .collect::<Result<Vec<_>, ()>>()?,
            _ => Vec::new(),
        };
        turns.push(SessionTurn {
            turn: opt_i64(map, "turn"),
            last_turn: opt_i64(map, "lastTurn"),
            files,
        });
    }

    let narrative: Option<Vec<mizar_narrative::TurnNarrativeSegment>> = if narrative_json == "null"
    {
        None
    } else {
        let root = parse_json(narrative_json).map_err(|_| ())?;
        match root {
            JsonValue::Array(items) => Some(
                items
                    .iter()
                    .map(|value| {
                        mizar_narrative::TurnNarrativeSegment::from_value(value).map_err(|_| ())
                    })
                    .collect::<Result<Vec<_>, ()>>()?,
            ),
            _ => return Err(()),
        }
    };

    let git_paths = str_array(git_paths_json)?;
    let borrowed: Vec<&str> = git_paths.iter().map(String::as_str).collect();
    let snapshot = aggregate_files(
        &turns,
        narrative.as_deref(),
        &[],
        &Default::default(),
        workspace_root,
        &borrowed,
    );
    let outputs = snapshot
        .outputs
        .iter()
        .map(|file| {
            let mut map = BTreeMap::new();
            map.insert("id".into(), JsonValue::String(file.id.clone()));
            map.insert("path".into(), JsonValue::String(file.path.clone()));
            map.insert(
                "previewPath".into(),
                file.preview_path
                    .as_ref()
                    .map(|path| JsonValue::String(path.clone()))
                    .unwrap_or(JsonValue::Null),
            );
            map.insert("fileName".into(), JsonValue::String(file.file_name.clone()));
            map.insert(
                "directory".into(),
                file.directory
                    .as_ref()
                    .map(|dir| JsonValue::String(dir.clone()))
                    .unwrap_or(JsonValue::Null),
            );
            map.insert(
                "kind".into(),
                JsonValue::String(preview_kind_wire(file.kind).into()),
            );
            map.insert(
                "delivered".into(),
                match &file.delivered {
                    Some(delivered) => {
                        let mut nested = BTreeMap::new();
                        nested.insert("path".into(), JsonValue::String(delivered.path.clone()));
                        nested.insert(
                            "detail".into(),
                            delivered
                                .detail
                                .as_ref()
                                .map(|detail| JsonValue::String(detail.clone()))
                                .unwrap_or(JsonValue::Null),
                        );
                        JsonValue::Object(nested)
                    }
                    None => JsonValue::Null,
                },
            );
            map.insert("isModified".into(), JsonValue::Bool(file.is_modified));
            map.insert("isCreated".into(), JsonValue::Bool(file.is_created));
            map.insert("addedLines".into(), JsonValue::Integer(file.added_lines));
            map.insert(
                "deletedLines".into(),
                JsonValue::Integer(file.deleted_lines),
            );
            map.insert(
                "latestTurn".into(),
                file.latest_turn
                    .map(JsonValue::Integer)
                    .unwrap_or(JsonValue::Null),
            );
            JsonValue::Object(map)
        })
        .collect();
    Ok(JsonValue::Array(outputs).to_json())
}

/// `CachedConversation.needsSeqPrecisionRepair`.
pub(crate) fn needs_precision_repair(
    delivered_seq: Option<i64>,
    seq_precision_fixed: Option<bool>,
) -> bool {
    needs_seq_precision_repair(delivered_seq, seq_precision_fixed)
}

/// `HistorySyncPolicy.isCurrent`.
pub(crate) fn history_is_current_at(
    synced_updated_at: Option<i64>,
    content_revision: Option<&str>,
    updated_at: i64,
    row_content_revision: Option<&str>,
) -> bool {
    let cached = CachedHistory {
        synced_updated_at,
        content_revision: content_revision.map(str::to_string),
        delivered_seq: None,
        seq_precision_fixed: None,
    };
    history_is_current(Some(&cached), updated_at, row_content_revision)
}

/// What the next `session.messages` read should claim.
#[derive(uniffi::Enum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum MessagesCursorKind {
    Unstated,
    Empty,
    After { seq: i64 },
}

/// `SessionMessagesCursor.resolving`.
pub(crate) fn messages_cursor_resolving(
    has_page: bool,
    delivered_seq: Option<i64>,
    seq_precision_fixed: Option<bool>,
) -> MessagesCursorKind {
    let page = if has_page {
        Some(CachedHistory {
            synced_updated_at: None,
            content_revision: None,
            delivered_seq,
            seq_precision_fixed,
        })
    } else {
        None
    };
    match MessagesCursor::resolving(page.as_ref()) {
        MessagesCursor::Unstated => MessagesCursorKind::Unstated,
        MessagesCursor::Empty => MessagesCursorKind::Empty,
        MessagesCursor::After(seq) => MessagesCursorKind::After { seq },
    }
}

/// `StashPullPolicy.shouldPull`.
pub(crate) fn stash_should_pull(
    local_agent_mode: bool,
    connected: bool,
    ready_phase: bool,
    relay_base_url: Option<&str>,
    seconds_since_last_pull: Option<f64>,
) -> bool {
    if local_agent_mode || connected || ready_phase {
        return false;
    }
    let Some(url) = relay_base_url else {
        return false;
    };
    if url.is_empty() {
        return false;
    }
    if let Some(elapsed) = seconds_since_last_pull {
        if elapsed < 60.0 {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_watermarks_follow_the_runtime() {
        assert!(needs_precision_repair(Some((1_i64 << 53) + 1), None));
        assert!(!needs_precision_repair(Some((1_i64 << 53) + 1), Some(true)));
        assert!(!needs_precision_repair(Some(1 << 53), None));
        assert!(history_is_current_at(Some(100), None, 100, None));
        assert!(!history_is_current_at(Some(99), None, 100, None));
        assert!(history_is_current_at(Some(100), Some("a"), 100, Some("a")));
        assert!(!history_is_current_at(Some(100), Some("a"), 100, Some("b")));
        assert!(history_is_current_at(Some(100), Some("a"), 100, Some("  ")));
        assert!(!history_is_current_at(None, None, 100, None));
    }

    #[test]
    fn normalizes_and_matches_git_paths() {
        assert_eq!(
            normalize(" ./repo/src/A.swift ", Some("./repo")),
            "src/A.swift"
        );
        let index = match_git_index(
            "/repo/docs/a.md",
            r#"["docs/a.md","README.md"]"#,
            Some("/repo"),
        )
        .expect("match");
        assert_eq!(index, 0);
        assert_eq!(
            match_git_index(
                "/tmp/Widget.swift",
                r#"["A/Widget.swift","B/Widget.swift"]"#,
                None
            )
            .expect("match"),
            -1
        );
    }

    #[test]
    fn messages_cursor_and_stash_policy() {
        assert_eq!(
            messages_cursor_resolving(false, None, None),
            MessagesCursorKind::Empty
        );
        assert_eq!(
            messages_cursor_resolving(true, None, None),
            MessagesCursorKind::Unstated
        );
        assert_eq!(
            messages_cursor_resolving(true, Some(42), None),
            MessagesCursorKind::After { seq: 42 }
        );
        assert_eq!(
            messages_cursor_resolving(true, Some((1_i64 << 53) + 1), None),
            MessagesCursorKind::Empty
        );
        assert!(stash_should_pull(
            false,
            false,
            false,
            Some("https://r/r/X"),
            None
        ));
        assert!(!stash_should_pull(
            false,
            false,
            false,
            Some("https://r/r/X"),
            Some(59.0)
        ));
        assert!(!stash_should_pull(
            false,
            true,
            false,
            Some("https://r/r/X"),
            None
        ));
        assert!(!stash_should_pull(false, false, false, None, None));
    }

    #[test]
    fn aggregates_turns_and_narrative() {
        let turns =
            r#"[{"turn":2,"lastTurn":null,"files":[{"path":"./docs/report.md","detail":"根因"}]}]"#;
        let segment = r#"[{
            "segmentId":"seg-1",
            "turn":2,
            "anchorSeq":2,
            "phase":"completed",
            "focus":"",
            "startedAt":1,
            "items":[{
                "id":"edit-1",
                "kind":"edit",
                "status":"done",
                "presentText":"","pastText":"",
                "filePath":"docs/report.md",
                "addedLines":5,
                "deletedLines":4
            }]
        }]"#;
        let json = aggregate_outputs_json(turns, segment, Some("/repo"), "[]").expect("aggregate");
        assert!(json.contains("\"addedLines\":5"));
        assert!(!json.contains("\"isDelivered\""));
        assert!(json.contains("\"isModified\":true"));
        assert!(json.contains("\"detail\":\"根因\""));
    }
}
