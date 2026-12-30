//! Preview history decisions. The index file and the legacy single-entry
//! decoder belong to `mizar-store`; this module only decides membership.

use std::collections::BTreeMap;

use crate::path::normalize_path;

/// How many opens one session remembers. `PreviewHistoryStore.limit`.
pub const PREVIEW_HISTORY_LIMIT: usize = 50;

/// One session's preview: which file, from which computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewTarget {
    pub session_id: String,
    pub host_id: String,
    pub path: String,
    pub detail: Option<String>,
}

impl PreviewTarget {
    /// `host|session|path`, using the path as opened, not the normalized one.
    pub fn id(&self) -> String {
        format!("{}|{}|{}", self.host_id, self.session_id, self.path)
    }
}

/// One file the operator opened, newest insertion first once remembered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewHistoryItem {
    pub target: PreviewTarget,
    /// Caller-supplied instant. Remembering does not sort on this value.
    pub viewed_at_ms: i64,
}

impl PreviewHistoryItem {
    pub fn id(&self) -> String {
        self.target.id()
    }
}

/// Per-session opens, newest first, capped at [`PREVIEW_HISTORY_LIMIT`].
///
/// A file opened again moves to the front; it does not become a second row.
/// Clearing a session drops that list only. This type holds no preview bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreviewHistory {
    sessions: BTreeMap<String, Vec<PreviewHistoryItem>>,
}

impl PreviewHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Newest open, or `None` when the session has none.
    pub fn last(&self, session_id: &str) -> Option<&PreviewTarget> {
        self.list(session_id).first().map(|item| &item.target)
    }

    /// The session's opens, newest first.
    pub fn list(&self, session_id: &str) -> &[PreviewHistoryItem] {
        self.sessions
            .get(session_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Record that a file was opened.
    ///
    /// An existing row with the same target id, or the same normalized path in
    /// this session, is removed before the new row is placed first. The list
    /// is then trimmed to [`PREVIEW_HISTORY_LIMIT`]. Insertion order is the
    /// order: an older `viewed_at_ms` still moves to the front.
    pub fn remember(&mut self, target: PreviewTarget, viewed_at_ms: i64) {
        let path = normalize_path(&target.path, None);
        let id = target.id();
        let items = self.sessions.entry(target.session_id.clone()).or_default();
        items.retain(|item| item.id() != id && normalize_path(&item.target.path, None) != path);
        items.insert(
            0,
            PreviewHistoryItem {
                target,
                viewed_at_ms,
            },
        );
        if items.len() > PREVIEW_HISTORY_LIMIT {
            items.truncate(PREVIEW_HISTORY_LIMIT);
        }
    }

    /// Drop one remembered open. Returns whether a row was removed.
    pub fn remove(&mut self, id: &str, session_id: &str) -> bool {
        let Some(items) = self.sessions.get_mut(session_id) else {
            return false;
        };
        let before = items.len();
        items.retain(|item| item.id() != id);
        if items.len() == before {
            return false;
        }
        if items.is_empty() {
            self.sessions.remove(session_id);
        }
        true
    }

    /// Forget one session's preview history.
    pub fn clear(&mut self, session_id: &str) {
        self.sessions.remove(session_id);
    }

    /// Same decision as [`Self::clear`].
    pub fn forget(&mut self, session_id: &str) {
        self.clear(session_id);
    }

    /// Forget every session's preview history.
    pub fn forget_all(&mut self) {
        self.sessions.clear();
    }
}
