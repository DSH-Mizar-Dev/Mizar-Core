//! Fold one session's deliveries, writes, and edits into a single file list.
//!
//! Ported from `SessionFilesAggregator`. Drawing the list is a view.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::path::{last_path_component, normalize_path, split_path};
use crate::preview::PreviewHistoryItem;

/// A file a turn declared as a deliverable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredFile {
    pub path: String,
    pub detail: Option<String>,
}

/// The slice of a turn the file fold reads.
///
/// `files` is `ConversationTurn.files` (deliverables, or none). The turn number
/// is `turn` or, when that is absent, `last_turn`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTurn {
    pub turn: Option<i64>,
    pub last_turn: Option<i64>,
    pub files: Vec<DeliveredFile>,
}

/// What one micro-action is. Only write, edit, and group children affect files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Read,
    Write,
    Edit,
    Search,
    Command,
    Browser,
    Remote,
    Subagent,
    Tool,
    Group,
}

/// One narrative action, reduced to the fields the file fold reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeAction {
    pub kind: ActionKind,
    pub target: Option<String>,
    pub file_path: Option<String>,
    pub added_lines: Option<i64>,
    pub deleted_lines: Option<i64>,
    pub children: Vec<NarrativeAction>,
}

/// One process row. `anchor_seq` is a log position and is ordered as `i64`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeSegment {
    pub segment_id: String,
    pub turn: Option<i64>,
    pub anchor_seq: Option<i64>,
    pub actions: Vec<NarrativeAction>,
}

/// Segments the fold walks. Order in this vec is not the reading order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeFold {
    pub segments: Vec<NarrativeSegment>,
}

/// One working-tree path the fold can match a preview against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileEntry {
    pub path: String,
    pub additions: i64,
    pub deletions: i64,
}

/// The kind a file name implies, by extension. Unknown stays [`PreviewKind::Other`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreviewKind {
    Markdown,
    Pdf,
    Word,
    Source,
    Image,
    Other,
}

impl PreviewKind {
    pub fn from_file_name(file_name: &str) -> Self {
        let name = last_path_component(file_name);
        let suffix = match name.rfind('.') {
            Some(dot) => name[dot + 1..].to_lowercase(),
            None => String::new(),
        };
        match suffix.as_str() {
            "md" | "markdown" | "mdown" | "mkd" => Self::Markdown,
            "pdf" => Self::Pdf,
            "docx" => Self::Word,
            "png" | "jpg" | "jpeg" | "jpe" => Self::Image,
            "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "java" | "py" | "pyw"
            | "swift" | "kt" | "kts" | "html" | "htm" | "css" | "scss" | "js" | "mjs" | "cjs"
            | "jsx" | "ts" | "tsx" | "json" | "jsonc" | "xml" | "yaml" | "yml" | "toml" | "sh"
            | "bash" | "zsh" | "sql" | "go" | "rs" | "rb" | "php" => Self::Source,
            _ => Self::Other,
        }
    }

    pub fn is_previewable(self) -> bool {
        self != Self::Other
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Markdown => "MD",
            Self::Pdf => "PDF",
            Self::Word => "DOC",
            Self::Source => "SRC",
            Self::Image => "IMG",
            Self::Other => "FILE",
        }
    }
}

/// One file this session produced or changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionOutputFile {
    /// Normalized path, or `name:<basename>` when a legacy host named only that.
    pub id: String,
    pub path: String,
    /// `None` only for a basename that matched neither a delivery nor one git path.
    pub preview_path: Option<String>,
    pub file_name: String,
    pub directory: Option<String>,
    pub kind: PreviewKind,
    pub delivered: Option<DeliveredFile>,
    pub is_modified: bool,
    pub is_created: bool,
    pub added_lines: i64,
    pub deleted_lines: i64,
    pub latest_turn: Option<i64>,
}

impl SessionOutputFile {
    pub fn is_delivered(&self) -> bool {
        self.delivered.is_some()
    }

    pub fn detail(&self) -> Option<&str> {
        self.delivered
            .as_ref()
            .and_then(|file| file.detail.as_deref())
    }
}

/// One remembered preview, plus whether its bytes are still on this phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionPreviewRecord {
    pub item: PreviewHistoryItem,
    pub is_cached_offline: bool,
}

impl SessionPreviewRecord {
    pub fn id(&self) -> String {
        self.item.id()
    }
}

/// Outputs first (delivered, then modified-only), then preview history as given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionFilesSnapshot {
    pub outputs: Vec<SessionOutputFile>,
    pub preview_history: Vec<SessionPreviewRecord>,
}

impl SessionFilesSnapshot {
    pub fn empty() -> Self {
        Self {
            outputs: Vec::new(),
            preview_history: Vec::new(),
        }
    }

    pub fn delivered_outputs(&self) -> Vec<&SessionOutputFile> {
        self.outputs
            .iter()
            .filter(|file| file.is_delivered())
            .collect()
    }

    pub fn modified_outputs(&self) -> Vec<&SessionOutputFile> {
        self.outputs
            .iter()
            .filter(|file| file.is_modified || file.is_created)
            .collect()
    }

    pub fn delivered_count(&self) -> usize {
        self.outputs
            .iter()
            .filter(|file| file.is_delivered())
            .count()
    }

    pub fn modified_count(&self) -> usize {
        self.outputs
            .iter()
            .filter(|file| file.is_modified || file.is_created)
            .count()
    }

    pub fn preview_count(&self) -> usize {
        self.preview_history.len()
    }
}

/// `SessionFilesAggregator.matchGitPath`.
///
/// Exact after normalization wins. An absolute preview may also match the
/// suffix `/<entry.path>` when the root was not available to strip. Several
/// suffix hits resolve to the longest unique path.
pub fn match_git_path<'a>(
    preview_path: &str,
    entries: &'a [GitFileEntry],
    workspace_root: Option<&str>,
) -> Option<&'a GitFileEntry> {
    let normalized = normalize_path(preview_path, workspace_root);
    if !normalized.is_empty() {
        if let Some(exact) = entries
            .iter()
            .find(|entry| normalize_path(&entry.path, workspace_root) == normalized)
        {
            return Some(exact);
        }
    }
    let raw = preview_path.trim();
    if !raw.starts_with('/') {
        return None;
    }
    let matches: Vec<&GitFileEntry> = entries
        .iter()
        .filter(|entry| ends_with_slash_path(raw, &entry.path))
        .collect();
    let longest = matches
        .iter()
        .map(|entry| entry.path.chars().count())
        .max()?;
    let mut tied = matches
        .into_iter()
        .filter(|entry| entry.path.chars().count() == longest);
    let first = tied.next()?;
    if tied.next().is_some() {
        None
    } else {
        Some(first)
    }
}

/// `SessionFilesAggregator.aggregate`.
///
/// Delivered files and write/edit actions that share a normalized path become
/// one row. Delivered rows come first, most recent delivery first; modified-only
/// rows follow, most recent action first. Preview history keeps the order it
/// was given and is not capped here — the cap is [`crate::PreviewHistory`].
pub fn aggregate_files(
    turns: &[SessionTurn],
    narrative: Option<&NarrativeFold>,
    preview_history: &[PreviewHistoryItem],
    cached_ids: &HashSet<String>,
    workspace_root: Option<&str>,
    git_paths: &[&str],
) -> SessionFilesSnapshot {
    let mut fold = Fold {
        workspace_root,
        git_paths: git_paths.iter().map(|path| (*path).to_string()).collect(),
        buckets: HashMap::new(),
        appearance: 0,
    };
    fold.record_delivered(turns);
    if let Some(narrative) = narrative {
        let mut segments: Vec<&NarrativeSegment> = narrative.segments.iter().collect();
        segments.sort_by(|left, right| reading_order(left, right));
        for segment in segments {
            fold.record(&segment.actions, segment.turn);
        }
    }
    let outputs = fold.ordered();
    let preview_history = preview_history
        .iter()
        .map(|item| SessionPreviewRecord {
            is_cached_offline: cached_ids.contains(&item.id()),
            item: item.clone(),
        })
        .collect();
    SessionFilesSnapshot {
        outputs,
        preview_history,
    }
}

fn reading_order(left: &NarrativeSegment, right: &NarrativeSegment) -> Ordering {
    match (left.anchor_seq, right.anchor_seq) {
        (Some(left_anchor), Some(right_anchor)) if left_anchor != right_anchor => {
            left_anchor.cmp(&right_anchor)
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        _ => left.segment_id.cmp(&right.segment_id),
    }
}

fn ends_with_slash_path(raw: &str, entry_path: &str) -> bool {
    let entry_path = entry_path.trim();
    if entry_path.is_empty() || !raw.ends_with(entry_path) {
        return false;
    }
    let split = raw.len() - entry_path.len();
    split > 0 && raw.as_bytes()[split - 1] == b'/'
}

struct Fold<'a> {
    workspace_root: Option<&'a str>,
    git_paths: Vec<String>,
    buckets: HashMap<String, Bucket>,
    appearance: i64,
}

#[derive(Debug, Clone, Default)]
struct Bucket {
    key: String,
    path: String,
    preview_path: Option<String>,
    delivered: Option<DeliveredFile>,
    is_modified: bool,
    is_created: bool,
    added_lines: i64,
    deleted_lines: i64,
    latest_turn: Option<i64>,
    delivery_turn: Option<i64>,
    delivery_appearance: i64,
    touch_turn: Option<i64>,
    touch_appearance: i64,
}

struct ResolvedPath {
    key: String,
    display: String,
    preview_path: Option<String>,
}

impl<'a> Fold<'a> {
    fn record_delivered(&mut self, turns: &[SessionTurn]) {
        for turn in turns {
            let turn_number = turn.turn.or(turn.last_turn);
            for file in &turn.files {
                self.appearance += 1;
                let normalized = normalize_path(&file.path, self.workspace_root);
                let key = if normalized.is_empty() {
                    fallback_key(last_path_component(&file.path))
                } else {
                    normalized.clone()
                };
                let display = display_path(&normalized, &file.path);
                let appearance = self.appearance;
                let bucket = self.touch(key);
                let previous = bucket.delivery_appearance;
                let existing = bucket.delivered.clone();
                bucket.path = display.clone();
                bucket.preview_path = Some(display);
                bucket.delivered =
                    Some(newer_detail(existing.as_ref(), file, appearance, previous));
                bucket.delivery_turn = later(bucket.delivery_turn, turn_number);
                bucket.delivery_appearance = appearance;
                bucket.latest_turn = later(bucket.latest_turn, turn_number);
            }
        }
    }

    fn record(&mut self, actions: &[NarrativeAction], turn: Option<i64>) {
        for action in actions {
            if matches!(action.kind, ActionKind::Write | ActionKind::Edit) {
                self.appearance += 1;
                self.apply(action, turn);
            }
            if !action.children.is_empty() {
                self.record(&action.children, turn);
            }
        }
    }

    fn apply(&mut self, action: &NarrativeAction, turn: Option<i64>) {
        let session_paths: Vec<String> = self
            .buckets
            .values()
            .map(|bucket| bucket.path.clone())
            .collect();
        let resolved = resolve(action, self.workspace_root, &session_paths, &self.git_paths);
        let appearance = self.appearance;
        let workspace_root = self.workspace_root;
        let bucket = self.touch(resolved.key);
        if bucket.path.is_empty() {
            bucket.path.clone_from(&resolved.display);
        }
        if bucket.preview_path.is_none() {
            bucket.preview_path.clone_from(&resolved.preview_path);
        }
        match action.kind {
            ActionKind::Write => bucket.is_created = true,
            ActionKind::Edit => bucket.is_modified = true,
            _ => {}
        }
        bucket.added_lines += action.added_lines.unwrap_or(0);
        bucket.deleted_lines += action.deleted_lines.unwrap_or(0);
        bucket.latest_turn = later(bucket.latest_turn, turn);
        bucket.touch_turn = later(bucket.touch_turn, turn);
        bucket.touch_appearance = appearance;
        if bucket.delivered.is_none() {
            if let Some(preview) = &resolved.preview_path {
                let normalized = normalize_path(preview, workspace_root);
                bucket.path = display_path(&normalized, preview);
            }
        }
    }

    fn touch(&mut self, key: String) -> &mut Bucket {
        self.buckets.entry(key).or_insert_with_key(|key| Bucket {
            key: key.clone(),
            ..Bucket::default()
        })
    }

    fn ordered(&self) -> Vec<SessionOutputFile> {
        let mut delivered: Vec<&Bucket> = self
            .buckets
            .values()
            .filter(|bucket| bucket.delivered.is_some())
            .collect();
        delivered.sort_by(|left, right| {
            recency(
                left.delivery_turn,
                left.delivery_appearance,
                right.delivery_turn,
                right.delivery_appearance,
            )
        });
        let mut modified: Vec<&Bucket> = self
            .buckets
            .values()
            .filter(|bucket| {
                bucket.delivered.is_none() && (bucket.is_modified || bucket.is_created)
            })
            .collect();
        modified.sort_by(|left, right| {
            recency(
                left.touch_turn,
                left.touch_appearance,
                right.touch_turn,
                right.touch_appearance,
            )
        });
        delivered
            .into_iter()
            .chain(modified)
            .map(output_file)
            .collect()
    }
}

fn resolve(
    action: &NarrativeAction,
    workspace_root: Option<&str>,
    session_paths: &[String],
    git_paths: &[String],
) -> ResolvedPath {
    if let Some(file_path) = trimmed_nonempty(action.file_path.as_deref()) {
        return path_result(file_path, workspace_root);
    }
    if let Some(target) = trimmed_nonempty(action.target.as_deref()) {
        if target.contains('/') {
            return path_result(target, workspace_root);
        }
    }
    let basename = action
        .target
        .as_deref()
        .map(str::trim)
        .filter(|target| !target.is_empty())
        .unwrap_or("");
    if !basename.is_empty() {
        if let Some(matched) = unique_path(basename, session_paths, workspace_root)
            .or_else(|| unique_path(basename, git_paths, workspace_root))
        {
            return path_result(&matched, workspace_root);
        }
    }
    let name = if basename.is_empty() {
        "file"
    } else {
        basename
    };
    ResolvedPath {
        key: fallback_key(name),
        display: name.to_string(),
        preview_path: None,
    }
}

fn path_result(raw: &str, workspace_root: Option<&str>) -> ResolvedPath {
    let normalized = normalize_path(raw, workspace_root);
    let display = display_path(&normalized, raw);
    let key = if normalized.is_empty() {
        fallback_key(last_path_component(raw))
    } else {
        normalized
    };
    ResolvedPath {
        key,
        display: display.clone(),
        preview_path: Some(display),
    }
}

fn unique_path(
    basename: &str,
    candidates: &[String],
    workspace_root: Option<&str>,
) -> Option<String> {
    let mut matches: HashMap<String, String> = HashMap::new();
    for candidate in candidates {
        let normalized = normalize_path(candidate, workspace_root);
        if normalized.is_empty() {
            continue;
        }
        if last_path_component(&normalized) != basename {
            continue;
        }
        matches
            .entry(normalized)
            .or_insert_with(|| candidate.clone());
    }
    if matches.len() == 1 {
        matches.into_values().next()
    } else {
        None
    }
}

fn output_file(bucket: &Bucket) -> SessionOutputFile {
    let path = if bucket.path.is_empty() {
        bucket.key.clone()
    } else {
        bucket.path.clone()
    };
    let (file_name, directory) = split_path(&path);
    SessionOutputFile {
        id: bucket.key.clone(),
        path,
        preview_path: bucket.preview_path.clone(),
        file_name: file_name.clone(),
        directory,
        kind: PreviewKind::from_file_name(&file_name),
        delivered: bucket.delivered.clone(),
        is_modified: bucket.is_modified,
        is_created: bucket.is_created,
        added_lines: bucket.added_lines,
        deleted_lines: bucket.deleted_lines,
        latest_turn: bucket.latest_turn,
    }
}

fn display_path(normalized: &str, raw: &str) -> String {
    if !normalized.is_empty() {
        return normalized.to_string();
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        raw.to_string()
    } else {
        trimmed.to_string()
    }
}

fn newer_detail(
    existing: Option<&DeliveredFile>,
    incoming: &DeliveredFile,
    appearance: i64,
    previous: i64,
) -> DeliveredFile {
    let Some(existing) = existing else {
        return incoming.clone();
    };
    if appearance >= previous {
        DeliveredFile {
            path: incoming.path.clone(),
            detail: incoming.detail.clone().or_else(|| existing.detail.clone()),
        }
    } else {
        DeliveredFile {
            path: existing.path.clone(),
            detail: existing.detail.clone().or_else(|| incoming.detail.clone()),
        }
    }
}

fn later(current: Option<i64>, next: Option<i64>) -> Option<i64> {
    match (current, next) {
        (Some(current), Some(next)) => Some(current.max(next)),
        (Some(current), None) => Some(current),
        (None, Some(next)) => Some(next),
        (None, None) => None,
    }
}

fn recency(
    turn: Option<i64>,
    appearance: i64,
    other_turn: Option<i64>,
    other_appearance: i64,
) -> Ordering {
    let left = turn.unwrap_or(i64::MIN);
    let right = other_turn.unwrap_or(i64::MIN);
    right.cmp(&left).then(other_appearance.cmp(&appearance))
}

fn fallback_key(name: &str) -> String {
    format!("name:{name}")
}

fn trimmed_nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}
