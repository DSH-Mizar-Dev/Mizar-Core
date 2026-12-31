//! Stateful session directory owner for `AppModel`.
//!
//! The shell keeps its observable mirrors for SwiftUI, but every directory
//! mutation and catalog transaction runs through this object. JSON shapes match
//! the 1.0.4 `SessionIndex` and `SessionRow` encodings.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use mizar_session::{
    applying_catalog, applying_legacy_list, decode_catalog, decode_index, decode_rows,
    decode_workspaces, encode_index, encode_rows, encode_workspaces,
    merge_legacy_workspace_membership, scope_sessions, scope_workspaces, SessionIndex, SessionRow,
    WorkspaceRow,
};
use serde_json::Value;

use crate::FfiError;

const KNOWN_AGENTS: &[&str] = &["dsh", "claude", "codex", "opencode", "grok", "antigravity"];

#[derive(uniffi::Record, Clone, Debug)]
pub struct DirectorySnapshotInfo {
    pub revision: u64,
    pub host_id: String,
    pub host_rows_json: String,
    pub historical_rows_json: String,
    pub titles_json: String,
    pub workspaces_json: Option<String>,
    pub overlay_entries_json: String,
    pub sessions_json: String,
    pub catalog_cursor: Option<String>,
    pub updated_at_reference: Option<f64>,
    pub sessions_known: bool,
    pub has_stored_index: bool,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct CatalogRequestInfo {
    pub request_id: u64,
    pub baseline_cursor: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug)]
pub struct DirectoryDecisionInfo {
    pub grant: bool,
    pub index_json: String,
}

#[derive(Clone)]
struct PendingRequest {
    scope_key: String,
    host_id: String,
    baseline_cursor: Option<String>,
    proposed: Option<SessionIndex>,
}

#[derive(Default)]
struct State {
    revision: u64,
    host_id: String,
    host_rows: Vec<SessionRow>,
    historical_rows: Vec<SessionRow>,
    titles: BTreeMap<String, String>,
    workspaces: Option<Vec<WorkspaceRow>>,
    overlay_entries: Vec<Value>,
    catalog_cursor: Option<String>,
    updated_at: Option<f64>,
    sessions_known: bool,
    has_stored_index: bool,
    engine: Option<String>,
    surface: Option<String>,
    last_merged: Option<Vec<SessionRow>>,
    next_request_id: u64,
    applied_sequence: BTreeMap<String, u64>,
    legacy_scopes: BTreeSet<String>,
}

#[derive(Default)]
struct Inner {
    state: State,
    pending: BTreeMap<u64, PendingRequest>,
}

#[derive(uniffi::Object)]
pub struct SessionDirectoryCore {
    inner: Mutex<Inner>,
}

fn named_engine(id: &str) -> Option<&str> {
    let (prefix, rest) = id.split_once(':')?;
    if rest.is_empty() || !KNOWN_AGENTS.contains(&prefix) {
        return None;
    }
    Some(prefix)
}

fn overlay_session_row(entry: &Value) -> Option<SessionRow> {
    let object = entry.as_object()?;
    let session_id = object.get("sessionId")?.as_str()?.to_string();
    let updated_at = object.get("updatedAt")?.as_f64()?;
    let title = object
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Some(SessionRow {
        session_id,
        updated_at,
        turn_started_at: None,
        running: false,
        blank: false,
        agent_available: true,
        cwd: None,
        parent_session_id: None,
        origin: None,
        source: None,
        title: Some(title),
        model: None,
        context: None,
        content_revision: None,
        provenance: None,
    })
}

fn overlay_ids(entries: &[Value]) -> BTreeSet<String> {
    entries
        .iter()
        .filter_map(|entry| entry.get("sessionId").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

fn surfaced(rows: Vec<SessionRow>, surface: Option<&str>) -> Vec<SessionRow> {
    let Some(surface) = surface else {
        return rows;
    };
    rows.into_iter()
        .filter(|row| {
            let gui = named_engine(&row.session_id).map(|engine| format!("{engine}_desktop"))
                == row.source;
            if surface == "gui" {
                gui
            } else {
                !gui
            }
        })
        .collect()
}

fn visible_host_rows(state: &State) -> Vec<SessionRow> {
    let scoped = scope_sessions(state.host_rows.clone(), state.engine.as_deref());
    surfaced(scoped, state.surface.as_deref())
}

fn visible_historical_rows(state: &State) -> Vec<SessionRow> {
    let scoped = scope_sessions(state.historical_rows.clone(), state.engine.as_deref());
    surfaced(scoped, state.surface.as_deref())
}

impl State {
    fn refresh_merged(&mut self) {
        let visible_host = visible_host_rows(self);
        let historical = visible_historical_rows(self);
        let mut host_ids: BTreeSet<String> = visible_host
            .iter()
            .map(|row| row.session_id.clone())
            .collect();
        host_ids.extend(historical.iter().map(|row| row.session_id.clone()));
        let mut overlay_rows = Vec::new();
        for entry in &self.overlay_entries {
            let Some(row) = overlay_session_row(entry) else {
                continue;
            };
            if host_ids.contains(&row.session_id) {
                continue;
            }
            if !self.titles.contains_key(&row.session_id) {
                if let Some(title) = row.title.as_ref().filter(|title| !title.is_empty()) {
                    self.titles.insert(row.session_id.clone(), title.clone());
                }
            }
            overlay_rows.push(row);
        }
        let mut combined: Vec<(f64, usize, SessionRow)> = Vec::new();
        for (index, row) in visible_host.into_iter().enumerate() {
            combined.push((row.updated_at, index, row));
        }
        let offset = combined.len();
        for (index, row) in overlay_rows.into_iter().enumerate() {
            combined.push((row.updated_at, offset + index, row));
        }
        combined.sort_by(|left, right| {
            right
                .0
                .partial_cmp(&left.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(left.1.cmp(&right.1))
        });
        self.last_merged = Some(combined.into_iter().map(|(_, _, row)| row).collect());
    }

    fn current_index(&self, host_id: &str, now_reference: f64) -> SessionIndex {
        let overlay = overlay_ids(&self.overlay_entries);
        let titles = self
            .titles
            .iter()
            .filter(|(key, _)| !overlay.contains(*key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        SessionIndex {
            host_id: host_id.to_string(),
            sessions: self.host_rows.clone(),
            titles,
            workspaces: self.workspaces.clone(),
            updated_at: self.updated_at.unwrap_or(now_reference),
            historical_sessions: if self.historical_rows.is_empty() {
                None
            } else {
                Some(self.historical_rows.clone())
            },
            catalog_cursor: self.catalog_cursor.clone(),
        }
    }

    fn adopt_index(&mut self, index: &SessionIndex) {
        self.host_id = index.host_id.clone();
        self.host_rows = scope_sessions(index.sessions.clone(), self.engine.as_deref());
        self.historical_rows = scope_sessions(
            index.historical_sessions.clone().unwrap_or_default(),
            self.engine.as_deref(),
        );
        self.catalog_cursor = index.catalog_cursor.clone();
        self.updated_at = Some(index.updated_at);
        for row in self.host_rows.iter().chain(self.historical_rows.iter()) {
            if let Some(title) = row.title.as_deref().filter(|title| !title.is_empty()) {
                self.titles
                    .insert(row.session_id.clone(), title.to_string());
            }
        }
        for (key, value) in &index.titles {
            self.titles.insert(key.clone(), value.clone());
        }
        if let Some(rows) = &index.workspaces {
            self.workspaces = Some(scope_workspaces(rows.clone(), self.engine.as_deref()));
        }
        self.has_stored_index = !self.host_rows.is_empty()
            || !self.historical_rows.is_empty()
            || self
                .workspaces
                .as_ref()
                .map(|rows| !rows.is_empty())
                .unwrap_or(false);
        self.sessions_known = true;
    }

    fn snapshot(&mut self) -> DirectorySnapshotInfo {
        self.refresh_merged();
        self.revision = self.revision.wrapping_add(1);
        let merged = self.last_merged.clone().unwrap_or_default();
        DirectorySnapshotInfo {
            revision: self.revision,
            host_id: self.host_id.clone(),
            host_rows_json: encode_rows(&self.host_rows).unwrap_or_else(|_| "[]".to_string()),
            historical_rows_json: encode_rows(&self.historical_rows)
                .unwrap_or_else(|_| "[]".to_string()),
            titles_json: serde_json::to_string(&self.titles).unwrap_or_else(|_| "{}".to_string()),
            workspaces_json: self
                .workspaces
                .as_ref()
                .and_then(|rows| encode_workspaces(rows).ok()),
            overlay_entries_json: serde_json::to_string(&self.overlay_entries)
                .unwrap_or_else(|_| "[]".to_string()),
            sessions_json: encode_rows(&merged).unwrap_or_else(|_| "[]".to_string()),
            catalog_cursor: self.catalog_cursor.clone(),
            updated_at_reference: self.updated_at,
            sessions_known: self.sessions_known,
            has_stored_index: self.has_stored_index,
        }
    }
}

impl State {
    fn last_combined(&self) -> Vec<SessionRow> {
        self.last_merged.clone().unwrap_or_default()
    }
}

fn decision_fail() -> DirectoryDecisionInfo {
    DirectoryDecisionInfo {
        grant: false,
        index_json: String::new(),
    }
}

#[uniffi::export]
impl SessionDirectoryCore {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
        }
    }

    pub fn snapshot(&self) -> DirectorySnapshotInfo {
        self.inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .state
            .snapshot()
    }

    pub fn clear_all(&self) -> DirectorySnapshotInfo {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let engine = inner.state.engine.clone();
        let surface = inner.state.surface.clone();
        inner.pending.clear();
        inner.state = State {
            engine,
            surface,
            ..State::default()
        };
        inner.state.snapshot()
    }

    pub fn note_written(&self, updated_at_reference: f64) -> DirectorySnapshotInfo {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.updated_at = Some(updated_at_reference);
        inner.state.snapshot()
    }

    pub fn set_scope(
        &self,
        engine: Option<String>,
        surface: Option<String>,
    ) -> DirectorySnapshotInfo {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.engine = engine;
        inner.state.surface = surface;
        inner.state.snapshot()
    }

    pub fn set_host_id(&self, host_id: String) -> DirectorySnapshotInfo {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.host_id = host_id;
        inner.state.snapshot()
    }

    pub fn adopt_index(
        &self,
        index_json: String,
        now_reference: f64,
    ) -> Result<DirectorySnapshotInfo, FfiError> {
        let index = decode_index(&index_json).map_err(|_| FfiError::BadPayload)?;
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.adopt_index(&index);
        let _ = now_reference;
        Ok(inner.state.snapshot())
    }

    pub fn current_index_json(
        &self,
        host_id: String,
        now_reference: f64,
    ) -> Result<String, FfiError> {
        let inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        encode_index(&inner.state.current_index(&host_id, now_reference))
            .map_err(|_| FfiError::BadPayload)
    }

    pub fn set_host_rows(&self, rows_json: String) -> Result<DirectorySnapshotInfo, FfiError> {
        let rows = decode_rows(&rows_json).map_err(|_| FfiError::BadPayload)?;
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.host_rows = rows;
        Ok(inner.state.snapshot())
    }

    pub fn set_workspaces(
        &self,
        rows_json: Option<String>,
    ) -> Result<DirectorySnapshotInfo, FfiError> {
        let rows = match rows_json {
            Some(text) => Some(decode_workspaces(&text).map_err(|_| FfiError::BadPayload)?),
            None => None,
        };
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.workspaces = rows;
        Ok(inner.state.snapshot())
    }

    pub fn set_title(&self, session_id: String, title: String) -> DirectorySnapshotInfo {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.titles.insert(session_id, title);
        inner.state.snapshot()
    }

    pub fn merge_titles(&self, rows_json: String) -> Result<DirectorySnapshotInfo, FfiError> {
        let rows = decode_rows(&rows_json).map_err(|_| FfiError::BadPayload)?;
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        for row in rows {
            if let Some(title) = row.title {
                if !title.is_empty() {
                    inner.state.titles.insert(row.session_id, title);
                }
            }
        }
        Ok(inner.state.snapshot())
    }

    pub fn set_running(
        &self,
        session_id: String,
        running: bool,
    ) -> Result<DirectorySnapshotInfo, FfiError> {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let mut changed = false;
        for row in &mut inner.state.host_rows {
            if row.session_id == session_id && row.running != running {
                row.running = running;
                changed = true;
                break;
            }
        }
        if !changed {
            return Ok(inner.state.snapshot());
        }
        Ok(inner.state.snapshot())
    }

    pub fn set_overlay(
        &self,
        entries_json: String,
        mark_sessions_known: bool,
    ) -> Result<DirectorySnapshotInfo, FfiError> {
        let entries: Vec<Value> =
            serde_json::from_str(&entries_json).map_err(|_| FfiError::BadPayload)?;
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.overlay_entries = entries;
        if mark_sessions_known && !inner.state.overlay_entries.is_empty() {
            inner.state.sessions_known = true;
        }
        inner.state.refresh_merged();
        if !inner.state.last_combined().is_empty() {
            inner.state.has_stored_index = true;
        }
        Ok(inner.state.snapshot())
    }

    pub fn set_sessions_known(&self, known: bool) -> DirectorySnapshotInfo {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.sessions_known = known;
        inner.state.snapshot()
    }

    pub fn set_has_stored_index(&self, has: bool) -> DirectorySnapshotInfo {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.has_stored_index = has;
        inner.state.snapshot()
    }

    pub fn is_legacy_scope(&self, scope_key: String) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .state
            .legacy_scopes
            .contains(&scope_key)
    }

    pub fn note_legacy_scope(&self, scope_key: String) {
        self.inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .state
            .legacy_scopes
            .insert(scope_key);
    }

    pub fn begin_request(&self, scope_key: String, host_id: String) -> CatalogRequestInfo {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        inner.state.next_request_id = inner.state.next_request_id.wrapping_add(1);
        let request_id = inner.state.next_request_id;
        let baseline_cursor = inner.state.catalog_cursor.clone();
        inner.pending.insert(
            request_id,
            PendingRequest {
                scope_key,
                host_id,
                baseline_cursor: baseline_cursor.clone(),
                proposed: None,
            },
        );
        CatalogRequestInfo {
            request_id,
            baseline_cursor,
        }
    }

    pub fn prepare_catalog(
        &self,
        request_id: u64,
        current_scope_key: Option<String>,
        result_json: String,
        allow_cursor_advance: bool,
        now_reference: f64,
    ) -> DirectoryDecisionInfo {
        let Ok(result) = decode_catalog(&result_json) else {
            return decision_fail();
        };
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let Some(request) = inner.pending.get(&request_id).cloned() else {
            return decision_fail();
        };
        if current_scope_key.as_deref() != Some(request.scope_key.as_str()) {
            inner.pending.remove(&request_id);
            return decision_fail();
        }
        if let Some(applied) = inner.state.applied_sequence.get(&request.scope_key) {
            if request_id <= *applied {
                inner.pending.remove(&request_id);
                return decision_fail();
            }
        }
        if request.baseline_cursor != inner.state.catalog_cursor {
            inner.pending.remove(&request_id);
            return decision_fail();
        }
        let baseline = inner.state.current_index(&request.host_id, now_reference);
        let mut proposed = applying_catalog(
            &baseline,
            &result,
            inner.state.engine.as_deref(),
            now_reference,
        );
        proposed.host_id = request.host_id.clone();
        if !allow_cursor_advance {
            proposed.catalog_cursor = request.baseline_cursor.clone();
        }
        let Ok(index_json) = encode_index(&proposed) else {
            inner.pending.remove(&request_id);
            return decision_fail();
        };
        if let Some(pending) = inner.pending.get_mut(&request_id) {
            pending.proposed = Some(proposed);
        }
        DirectoryDecisionInfo {
            grant: true,
            index_json,
        }
    }

    pub fn prepare_legacy_list(
        &self,
        request_id: u64,
        current_scope_key: Option<String>,
        items_json: String,
        workspace_items_json: Option<String>,
        workspaces_complete: bool,
        now_reference: f64,
    ) -> DirectoryDecisionInfo {
        let Ok(items) = decode_rows(&items_json) else {
            return decision_fail();
        };
        let workspace_rows = match workspace_items_json {
            Some(text) => match decode_workspaces(&text) {
                Ok(rows) => Some(rows),
                Err(_) => return decision_fail(),
            },
            None => None,
        };
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let Some(request) = inner.pending.get(&request_id).cloned() else {
            return decision_fail();
        };
        if current_scope_key.as_deref() != Some(request.scope_key.as_str()) {
            inner.pending.remove(&request_id);
            return decision_fail();
        }
        if let Some(applied) = inner.state.applied_sequence.get(&request.scope_key) {
            if request_id <= *applied {
                inner.pending.remove(&request_id);
                return decision_fail();
            }
        }
        if request.baseline_cursor != inner.state.catalog_cursor {
            inner.pending.remove(&request_id);
            return decision_fail();
        }
        let baseline = inner.state.current_index(&request.host_id, now_reference);
        let mut proposed = applying_legacy_list(
            &baseline,
            items.clone(),
            inner.state.engine.as_deref(),
            now_reference,
        );
        if workspaces_complete {
            if let Some(fresh) = workspace_rows {
                let listed: BTreeSet<String> =
                    items.iter().map(|row| row.session_id.clone()).collect();
                let retained: BTreeSet<String> = proposed
                    .sessions
                    .iter()
                    .map(|row| row.session_id.clone())
                    .collect();
                let merged = merge_legacy_workspace_membership(
                    fresh,
                    proposed.workspaces.clone(),
                    &listed,
                    &retained,
                );
                proposed.workspaces = Some(merged);
            }
        }
        proposed.host_id = request.host_id.clone();
        proposed.catalog_cursor = request.baseline_cursor.clone();
        let Ok(index_json) = encode_index(&proposed) else {
            inner.pending.remove(&request_id);
            return decision_fail();
        };
        if let Some(pending) = inner.pending.get_mut(&request_id) {
            pending.proposed = Some(proposed);
        }
        DirectoryDecisionInfo {
            grant: true,
            index_json,
        }
    }

    pub fn reject_prepared(&self, request_id: u64) {
        self.inner
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .pending
            .remove(&request_id);
    }

    pub fn commit_prepared(
        &self,
        request_id: u64,
        current_scope_key: Option<String>,
    ) -> Option<DirectorySnapshotInfo> {
        let mut inner = self.inner.lock().unwrap_or_else(|error| error.into_inner());
        let request = inner.pending.get(&request_id)?.clone();
        if current_scope_key.as_deref() != Some(request.scope_key.as_str()) {
            inner.pending.remove(&request_id);
            return None;
        }
        if request.baseline_cursor != inner.state.catalog_cursor {
            inner.pending.remove(&request_id);
            return None;
        }
        if let Some(applied) = inner.state.applied_sequence.get(&request.scope_key) {
            if request_id <= *applied {
                inner.pending.remove(&request_id);
                return None;
            }
        }
        let proposed = inner.pending.get(&request_id)?.proposed.clone()?;
        inner.state.adopt_index(&proposed);
        inner
            .state
            .applied_sequence
            .insert(request.scope_key.clone(), request_id);
        inner.pending.remove(&request_id);
        Some(inner.state.snapshot())
    }
}

impl Default for SessionDirectoryCore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(id: &str, updated_at: f64, title: Option<&str>) -> Value {
        let mut row = json!({
            "sessionId": id,
            "updatedAt": updated_at,
            "running": false,
            "blank": false,
            "agentAvailable": true,
        });
        if let Some(title) = title {
            row["title"] = json!(title);
        }
        row
    }

    #[test]
    fn catalog_transaction_owns_cursor_rows_titles_and_scope_ordering() {
        let core = SessionDirectoryCore::new();
        core.set_scope(Some("dsh".into()), None);
        let request = core.begin_request("scope-1".into(), "host-1".into());
        assert_eq!(request.baseline_cursor, None);
        let result = json!({
            "cursor": "sc1.new.1",
            "complete": true,
            "reset": true,
            "items": [row("dsh:a", 20.0, Some("Alpha"))],
            "workspaceItems": [],
            "retiredSessionIds": [],
            "removedWorkspaceIds": [],
        });
        let decision = core.prepare_catalog(
            request.request_id,
            Some("scope-1".into()),
            result.to_string(),
            true,
            -978305200.0,
        );
        assert!(decision.grant);
        let snapshot = core
            .commit_prepared(request.request_id, Some("scope-1".into()))
            .expect("committed");
        assert_eq!(snapshot.catalog_cursor.as_deref(), Some("sc1.new.1"));
        assert!(snapshot.sessions_known);
        let rows: Vec<SessionRow> = serde_json::from_str(&snapshot.host_rows_json).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title.as_deref(), Some("Alpha"));
        let titles: BTreeMap<String, String> = serde_json::from_str(&snapshot.titles_json).unwrap();
        assert_eq!(titles.get("dsh:a").map(String::as_str), Some("Alpha"));

        // A stale scope key is refused and cannot publish.
        let stale = core.begin_request("scope-2".into(), "host-1".into());
        let refused = core.prepare_catalog(
            stale.request_id,
            Some("scope-other".into()),
            result.to_string(),
            true,
            -978305200.0,
        );
        assert!(!refused.grant);
        assert!(core
            .commit_prepared(stale.request_id, Some("scope-other".into()))
            .is_none());
    }

    #[test]
    fn overlay_adds_rows_without_overwriting_host_titles_and_running_updates_publish() {
        let core = SessionDirectoryCore::new();
        core.set_scope(None, None);
        let index = json!({
            "hostId": "host-1",
            "sessions": [row("s1", 10.0, Some("Host"))],
            "titles": {},
            "updatedAt": -978306200.0,
        });
        let snapshot = core.adopt_index(index.to_string(), -978305200.0).unwrap();
        assert!(snapshot.host_rows_json.contains("Host"));
        let overlay = json!([{
            "sessionId": "s2",
            "updatedAt": 20.0,
            "title": "Overlay",
            "storedAt": 5.0
        }]);
        let snapshot = core.set_overlay(overlay.to_string(), true).unwrap();
        let sessions: Vec<SessionRow> = serde_json::from_str(&snapshot.sessions_json).unwrap();
        let ids: Vec<&str> = sessions.iter().map(|row| row.session_id.as_str()).collect();
        assert_eq!(ids, ["s2", "s1"]);
        assert!(snapshot.has_stored_index);
        assert!(snapshot.sessions_known);
        // Overlay titles never leak into the persisted index.
        let index_json = core
            .current_index_json("host-1".into(), -978305200.0)
            .unwrap();
        let index: SessionIndex = serde_json::from_str(&index_json).unwrap();
        assert!(!index.titles.contains_key("s2"));

        let snapshot = core.set_running("s1".into(), true).unwrap();
        let rows: Vec<SessionRow> = serde_json::from_str(&snapshot.sessions_json).unwrap();
        let s1 = rows.iter().find(|row| row.session_id == "s1").unwrap();
        assert!(s1.running);
    }
}
