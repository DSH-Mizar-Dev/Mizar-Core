//! Durable session and workspace directory rules, ported from iOS 1.0.4.
//!
//! The shell owns `SessionIndex` JSON and persistence. These functions apply
//! legacy rows, archives, catalog deltas, and agent scoping to that JSON while
//! keeping the 1.0.4 Swift encoding shape.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

const KNOWN_AGENTS: &[&str] = &["dsh", "claude", "codex", "opencode", "grok", "antigravity"];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub session_id: String,
    pub updated_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_started_at: Option<f64>,
    pub running: bool,
    pub blank: bool,
    pub agent_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRow {
    pub workspace_id: String,
    pub path: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionIndex {
    pub host_id: String,
    pub sessions: Vec<SessionRow>,
    #[serde(default)]
    pub titles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspaces: Option<Vec<WorkspaceRow>>,
    pub updated_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub historical_sessions: Option<Vec<SessionRow>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCatalogResult {
    #[serde(default)]
    cursor: Option<String>,
    complete: bool,
    reset: bool,
    items: Vec<SessionRow>,
    workspace_items: Vec<WorkspaceRow>,
    retired_session_ids: Vec<String>,
    removed_workspace_ids: Vec<String>,
}

fn nonblank(value: Option<&str>) -> Option<String> {
    let value = value?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn named(incoming: Option<&str>, current: Option<&str>) -> Option<String> {
    nonblank(incoming).or_else(|| current.map(str::to_string))
}

/// The agent a prefixed id names, when the prefix is one of the known agents.
fn named_engine(id: &str) -> Option<&str> {
    let (prefix, rest) = id.split_once(':')?;
    if rest.is_empty() || !KNOWN_AGENTS.contains(&prefix) {
        return None;
    }
    Some(prefix)
}

fn is_owned(id: &str, agent_id: Option<&str>) -> bool {
    let Some(agent_id) = agent_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return true;
    };
    match named_engine(id) {
        Some(prefix) => prefix == agent_id,
        None => true,
    }
}

fn row_engine(row: &WorkspaceRow) -> Option<&str> {
    match row.engine.as_deref() {
        Some(engine) if !engine.is_empty() => Some(engine),
        _ => named_engine(&row.workspace_id),
    }
}

/// The rows a connection bound to one agent may draw.
pub fn scope_sessions(rows: Vec<SessionRow>, agent_id: Option<&str>) -> Vec<SessionRow> {
    let Some(engine) = agent_id.filter(|engine| !engine.is_empty()) else {
        return rows;
    };
    rows.into_iter()
        .filter(|row| match named_engine(&row.session_id) {
            Some(named) => named == engine,
            None => true,
        })
        .collect()
}

/// The workspaces a connection bound to one agent may draw.
pub fn scope_workspaces(rows: Vec<WorkspaceRow>, agent_id: Option<&str>) -> Vec<WorkspaceRow> {
    let Some(engine) = agent_id.filter(|engine| !engine.is_empty()) else {
        return rows;
    };
    rows.into_iter()
        .filter(|row| match row_engine(row) {
            Some(named) => named == engine,
            None => true,
        })
        .collect()
}

#[derive(Clone, Copy)]
enum ContentRevisionPolicy {
    CarryObserved,
    TakeSupplied,
}

fn merge_row(
    current: &SessionRow,
    incoming: &SessionRow,
    policy: ContentRevisionPolicy,
) -> SessionRow {
    let revision = nonblank(incoming.content_revision.as_deref());
    let content_revision = match policy {
        ContentRevisionPolicy::CarryObserved => {
            revision.or_else(|| current.content_revision.clone())
        }
        ContentRevisionPolicy::TakeSupplied => revision,
    };
    SessionRow {
        session_id: incoming.session_id.clone(),
        updated_at: incoming.updated_at,
        turn_started_at: incoming.turn_started_at.or(current.turn_started_at),
        running: incoming.running,
        blank: incoming.blank,
        agent_available: incoming.agent_available,
        cwd: named(incoming.cwd.as_deref(), current.cwd.as_deref()),
        parent_session_id: named(
            incoming.parent_session_id.as_deref(),
            current.parent_session_id.as_deref(),
        ),
        origin: named(incoming.origin.as_deref(), current.origin.as_deref()),
        source: named(incoming.source.as_deref(), current.source.as_deref()),
        title: named(incoming.title.as_deref(), current.title.as_deref()),
        model: named(incoming.model.as_deref(), current.model.as_deref()),
        context: incoming.context.clone().or_else(|| current.context.clone()),
        content_revision,
        provenance: incoming
            .provenance
            .clone()
            .or_else(|| current.provenance.clone()),
    }
}

fn merge_workspace(current: &WorkspaceRow, incoming: &WorkspaceRow) -> WorkspaceRow {
    WorkspaceRow {
        workspace_id: incoming.workspace_id.clone(),
        path: incoming.path.clone(),
        title: incoming.title.clone(),
        session_ids: incoming
            .session_ids
            .clone()
            .or_else(|| current.session_ids.clone()),
        engine: incoming.engine.clone().or_else(|| current.engine.clone()),
    }
}

fn sorted_rows(rows: Vec<SessionRow>) -> Vec<SessionRow> {
    let mut rows = rows;
    rows.sort_by(|left, right| {
        right
            .updated_at
            .partial_cmp(&left.updated_at)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.session_id.cmp(&right.session_id))
    });
    rows
}

fn rows_by_id(rows: Vec<SessionRow>) -> BTreeMap<String, SessionRow> {
    let mut by_id: BTreeMap<String, SessionRow> = BTreeMap::new();
    for row in rows {
        if let Some(current) = by_id.get(&row.session_id) {
            let merged = merge_row(current, &row, ContentRevisionPolicy::CarryObserved);
            by_id.insert(row.session_id.clone(), merged);
        } else {
            by_id.insert(row.session_id.clone(), row);
        }
    }
    by_id
}

fn record_title(row: &SessionRow, titles: &mut BTreeMap<String, String>) {
    if let Some(title) = row.title.as_deref() {
        if !title.trim().is_empty() {
            titles.insert(row.session_id.clone(), title.to_string());
        }
    }
}

fn remove_membership(
    session_id: &str,
    workspaces: Option<Vec<WorkspaceRow>>,
) -> Option<Vec<WorkspaceRow>> {
    workspaces.map(|rows| {
        rows.into_iter()
            .map(|workspace| match workspace.session_ids {
                Some(ids) if ids.iter().any(|id| id == session_id) => WorkspaceRow {
                    session_ids: Some(ids.into_iter().filter(|id| id != session_id).collect()),
                    ..workspace
                },
                Some(ids) => WorkspaceRow {
                    session_ids: Some(ids),
                    ..workspace
                },
                None => workspace,
            })
            .collect()
    })
}

fn workspaces_by_id(rows: Vec<WorkspaceRow>) -> BTreeMap<String, WorkspaceRow> {
    let mut by_id = BTreeMap::new();
    for row in rows {
        by_id.insert(row.workspace_id.clone(), row);
    }
    by_id
}

fn replacing_workspaces(
    incoming: Vec<WorkspaceRow>,
    existing: Option<Vec<WorkspaceRow>>,
) -> Option<Vec<WorkspaceRow>> {
    let current = workspaces_by_id(existing.unwrap_or_default());
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut replacement: Vec<WorkspaceRow> = Vec::new();
    let mut indexes: BTreeMap<String, usize> = BTreeMap::new();
    for row in incoming {
        let merged = match current.get(&row.workspace_id) {
            Some(previous) => merge_workspace(previous, &row),
            None => row,
        };
        if seen.insert(merged.workspace_id.clone()) {
            indexes.insert(merged.workspace_id.clone(), replacement.len());
            replacement.push(merged);
        } else if let Some(&index) = indexes.get(&merged.workspace_id) {
            replacement[index] = merge_workspace(&replacement[index], &merged);
        }
    }
    Some(replacement)
}

fn upsert_workspaces(
    incoming: Vec<WorkspaceRow>,
    existing: Option<Vec<WorkspaceRow>>,
    removed_ids: &BTreeSet<String>,
) -> Option<Vec<WorkspaceRow>> {
    if existing.is_none() && incoming.is_empty() {
        return existing;
    }
    let mut rows: Vec<WorkspaceRow> = existing
        .unwrap_or_default()
        .into_iter()
        .filter(|row| !removed_ids.contains(&row.workspace_id))
        .collect();
    let mut indexes: BTreeMap<String, usize> = BTreeMap::new();
    for (index, row) in rows.iter().enumerate() {
        indexes.insert(row.workspace_id.clone(), index);
    }
    for row in incoming {
        if let Some(&index) = indexes.get(&row.workspace_id) {
            rows[index] = merge_workspace(&rows[index], &row);
        } else {
            indexes.insert(row.workspace_id.clone(), rows.len());
            rows.push(row);
        }
    }
    Some(rows)
}

#[allow(clippy::too_many_arguments)]
fn finalized(
    index: &SessionIndex,
    sessions: Vec<SessionRow>,
    historical_sessions: Vec<SessionRow>,
    titles: BTreeMap<String, String>,
    workspaces: Option<Vec<WorkspaceRow>>,
    catalog_cursor: Option<String>,
    at: f64,
) -> SessionIndex {
    let ordered_active = sorted_rows(sessions);
    let active_ids: BTreeSet<String> = ordered_active
        .iter()
        .map(|row| row.session_id.clone())
        .collect();
    let ordered_historical = sorted_rows(
        historical_sessions
            .into_iter()
            .filter(|row| !active_ids.contains(&row.session_id))
            .collect(),
    );
    let historical_value = if ordered_historical.is_empty() {
        if index.historical_sessions.is_none() {
            None
        } else {
            Some(Vec::new())
        }
    } else {
        Some(ordered_historical)
    };
    let candidate = SessionIndex {
        host_id: index.host_id.clone(),
        sessions: ordered_active,
        titles,
        workspaces,
        updated_at: index.updated_at,
        historical_sessions: historical_value,
        catalog_cursor,
    };
    if candidate == *index {
        return index.clone();
    }
    SessionIndex {
        updated_at: at,
        ..candidate
    }
}

/// Apply legacy rows additively to a stored index.
pub fn merging_legacy(
    index: &SessionIndex,
    legacy: Vec<SessionRow>,
    agent_id: Option<&str>,
    at: f64,
) -> SessionIndex {
    let scoped = scope_sessions(legacy, agent_id);
    if scoped.is_empty() {
        return index.clone();
    }
    let mut active = rows_by_id(index.sessions.clone());
    let historical = rows_by_id(index.historical_sessions.clone().unwrap_or_default());
    let mut titles = index.titles.clone();
    for row in scoped {
        if historical.contains_key(&row.session_id) {
            continue;
        }
        let merged = match active.get(&row.session_id) {
            Some(current) => merge_row(current, &row, ContentRevisionPolicy::CarryObserved),
            None => row,
        };
        record_title(&merged, &mut titles);
        active.insert(merged.session_id.clone(), merged);
    }
    finalized(
        index,
        active.into_values().collect(),
        historical.into_values().collect(),
        titles,
        index.workspaces.clone(),
        index.catalog_cursor.clone(),
        at,
    )
}

fn list_covers_stored_rows(active_ids: &BTreeSet<String>, incoming_ids: &BTreeSet<String>) -> bool {
    if incoming_ids.is_empty() || active_ids.is_empty() {
        return false;
    }
    let kept = active_ids.intersection(incoming_ids).count();
    let missing = active_ids.len().saturating_sub(kept);
    kept * 2 >= active_ids.len() && missing <= kept
}

/// Apply one live legacy `session.list` from a host without `session.catalog`.
pub fn applying_legacy_list(
    index: &SessionIndex,
    legacy: Vec<SessionRow>,
    agent_id: Option<&str>,
    at: f64,
) -> SessionIndex {
    let scoped = scope_sessions(legacy.clone(), agent_id);
    if scoped.is_empty() {
        return index.clone();
    }
    let active_ids: BTreeSet<String> = index
        .sessions
        .iter()
        .map(|row| row.session_id.clone())
        .filter(|id| is_owned(id, agent_id))
        .collect();
    let incoming_ids: BTreeSet<String> = scoped.iter().map(|row| row.session_id.clone()).collect();
    if !list_covers_stored_rows(&active_ids, &incoming_ids) {
        return merging_legacy(index, legacy, agent_id, at);
    }

    let mut active = rows_by_id(index.sessions.clone());
    let mut historical = rows_by_id(index.historical_sessions.clone().unwrap_or_default());
    let mut titles = index.titles.clone();
    let mut workspaces = index.workspaces.clone();

    for row in scoped {
        let previous = active
            .get(&row.session_id)
            .or_else(|| historical.get(&row.session_id));
        let merged = match previous {
            Some(current) => merge_row(current, &row, ContentRevisionPolicy::CarryObserved),
            None => row,
        };
        record_title(&merged, &mut titles);
        historical.remove(&merged.session_id);
        active.insert(merged.session_id.clone(), merged);
    }
    for session_id in &active_ids {
        if !incoming_ids.contains(session_id) {
            if let Some(retired) = active.remove(session_id) {
                historical.insert(session_id.clone(), retired);
                workspaces = remove_membership(session_id, workspaces);
            }
        }
    }
    finalized(
        index,
        active.into_values().collect(),
        historical.into_values().collect(),
        titles,
        workspaces,
        index.catalog_cursor.clone(),
        at,
    )
}

/// Move one active session to the retained historical rows.
pub fn archiving(index: &SessionIndex, session_id: &str, at: f64) -> SessionIndex {
    let mut active = rows_by_id(index.sessions.clone());
    let mut historical = rows_by_id(index.historical_sessions.clone().unwrap_or_default());
    let Some(archived) = active.remove(session_id) else {
        return index.clone();
    };
    historical.insert(session_id.to_string(), archived);
    let workspaces = remove_membership(session_id, index.workspaces.clone());
    finalized(
        index,
        active.into_values().collect(),
        historical.into_values().collect(),
        index.titles.clone(),
        workspaces,
        index.catalog_cursor.clone(),
        at,
    )
}

/// Apply one `session.catalog` result.
pub fn applying_catalog(
    index: &SessionIndex,
    result: &SessionCatalogResult,
    agent_id: Option<&str>,
    at: f64,
) -> SessionIndex {
    let items = scope_sessions(result.items.clone(), agent_id);
    let workspace_items = scope_workspaces(result.workspace_items.clone(), agent_id);
    let retired_ids: Vec<String> = result
        .retired_session_ids
        .iter()
        .filter(|id| is_owned(id, agent_id))
        .cloned()
        .collect();
    let removed_workspace_ids: BTreeSet<String> = result
        .removed_workspace_ids
        .iter()
        .filter(|id| is_owned(id, agent_id))
        .cloned()
        .collect();
    let incoming_ids: BTreeSet<String> = items.iter().map(|row| row.session_id.clone()).collect();
    let result_cursor = nonblank(result.cursor.as_deref());
    let has_delta_baseline = result.reset || nonblank(index.catalog_cursor.as_deref()).is_some();
    let is_authoritative = result.complete && result_cursor.is_some() && has_delta_baseline;

    if is_authoritative
        && !result.reset
        && items.is_empty()
        && workspace_items.is_empty()
        && retired_ids.is_empty()
        && removed_workspace_ids.is_empty()
    {
        if result_cursor == index.catalog_cursor {
            return index.clone();
        }
        let mut cursor_only = index.clone();
        cursor_only.catalog_cursor = result_cursor;
        cursor_only.updated_at = at;
        return cursor_only;
    }
    if !is_authoritative && items.is_empty() && workspace_items.is_empty() {
        return index.clone();
    }

    let mut active = rows_by_id(index.sessions.clone());
    let mut historical = rows_by_id(index.historical_sessions.clone().unwrap_or_default());
    let mut titles = index.titles.clone();
    let mut workspaces = index.workspaces.clone();
    let mut catalog_cursor = index.catalog_cursor.clone();

    if !is_authoritative {
        for row in items {
            if !active.contains_key(&row.session_id) && historical.contains_key(&row.session_id) {
                continue;
            }
            let merged = match active.get(&row.session_id) {
                Some(current) => merge_row(current, &row, ContentRevisionPolicy::CarryObserved),
                None => row,
            };
            record_title(&merged, &mut titles);
            active.insert(merged.session_id.clone(), merged);
        }
        workspaces = upsert_workspaces(workspace_items, workspaces, &BTreeSet::new());
        return finalized(
            index,
            active.into_values().collect(),
            historical.into_values().collect(),
            titles,
            workspaces,
            catalog_cursor,
            at,
        );
    }

    if result.reset {
        let mut replacement: BTreeMap<String, SessionRow> = BTreeMap::new();
        for row in items {
            let previous = active
                .get(&row.session_id)
                .or_else(|| historical.get(&row.session_id))
                .or_else(|| replacement.get(&row.session_id));
            let merged = match previous {
                Some(current) => merge_row(current, &row, ContentRevisionPolicy::TakeSupplied),
                None => row,
            };
            replacement.insert(merged.session_id.clone(), merged);
        }
        for session_id in replacement.keys() {
            historical.remove(session_id);
        }
        for (session_id, row) in &active {
            if !replacement.contains_key(session_id) {
                historical.insert(session_id.clone(), row.clone());
            }
        }
        active = replacement;
        for row in active.values() {
            record_title(row, &mut titles);
        }
        workspaces = replacing_workspaces(workspace_items, workspaces);
    } else {
        for row in items {
            let previous = active
                .get(&row.session_id)
                .or_else(|| historical.get(&row.session_id));
            let merged = match previous {
                Some(current) => merge_row(current, &row, ContentRevisionPolicy::TakeSupplied),
                None => row,
            };
            record_title(&merged, &mut titles);
            historical.remove(&merged.session_id);
            active.insert(merged.session_id.clone(), merged);
        }
        for session_id in &retired_ids {
            if !incoming_ids.contains(session_id) {
                if let Some(row) = active.remove(session_id) {
                    historical.insert(session_id.clone(), row);
                }
            }
        }
        workspaces = upsert_workspaces(workspace_items, workspaces, &removed_workspace_ids);
    }

    if let Some(cursor) = result_cursor {
        catalog_cursor = Some(cursor);
    }
    finalized(
        index,
        active.into_values().collect(),
        historical.into_values().collect(),
        titles,
        workspaces,
        catalog_cursor,
        at,
    )
}

/// Complete legacy workspace answers preserve old membership under the narrow
/// rules described on `AppModel.mergingLegacyWorkspaceMembership`.
pub fn merge_legacy_workspace_membership(
    fresh: Vec<WorkspaceRow>,
    current: Option<Vec<WorkspaceRow>>,
    listed_session_ids: &BTreeSet<String>,
    retained_session_ids: &BTreeSet<String>,
) -> Vec<WorkspaceRow> {
    let previous: BTreeMap<String, WorkspaceRow> = current
        .unwrap_or_default()
        .into_iter()
        .map(|row| (row.workspace_id.clone(), row))
        .collect();
    let mut assigned_by_fresh: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for workspace in &fresh {
        for session_id in workspace.session_ids.clone().unwrap_or_default() {
            assigned_by_fresh
                .entry(session_id)
                .or_default()
                .insert(workspace.workspace_id.clone());
        }
    }
    let assigned_elsewhere = |session_id: &str, workspace_id: &str| {
        assigned_by_fresh
            .get(session_id)
            .map(|ids| ids.iter().any(|id| id != workspace_id))
            .unwrap_or(false)
    };
    fresh
        .into_iter()
        .map(|row| {
            let Some(old_membership) = previous
                .get(&row.workspace_id)
                .and_then(|old| old.session_ids.clone())
            else {
                return row;
            };
            let session_ids = match &row.session_ids {
                Some(explicit) if explicit.is_empty() => old_membership
                    .into_iter()
                    .filter(|session_id| {
                        !listed_session_ids.contains(session_id)
                            && retained_session_ids.contains(session_id)
                            && !assigned_elsewhere(session_id, &row.workspace_id)
                    })
                    .collect(),
                Some(explicit) => explicit.clone(),
                None => old_membership
                    .into_iter()
                    .filter(|session_id| !assigned_elsewhere(session_id, &row.workspace_id))
                    .collect(),
            };
            WorkspaceRow {
                session_ids: Some(session_ids),
                ..row
            }
        })
        .collect()
}

/// Decode and re-encode the shell's `SessionIndex` JSON.
pub fn decode_index(json: &str) -> Result<SessionIndex, String> {
    serde_json::from_str(json).map_err(|error: serde_json::Error| error.to_string())
}

pub fn encode_index(index: &SessionIndex) -> Result<String, String> {
    serde_json::to_string(index).map_err(|error: serde_json::Error| error.to_string())
}

pub fn decode_rows(json: &str) -> Result<Vec<SessionRow>, String> {
    serde_json::from_str(json).map_err(|error: serde_json::Error| error.to_string())
}

pub fn encode_rows(rows: &[SessionRow]) -> Result<String, String> {
    serde_json::to_string(rows).map_err(|error: serde_json::Error| error.to_string())
}

pub fn decode_workspaces(json: &str) -> Result<Vec<WorkspaceRow>, String> {
    serde_json::from_str(json).map_err(|error: serde_json::Error| error.to_string())
}

pub fn encode_workspaces(rows: &[WorkspaceRow]) -> Result<String, String> {
    serde_json::to_string(rows).map_err(|error: serde_json::Error| error.to_string())
}

pub fn decode_catalog(json: &str) -> Result<SessionCatalogResult, String> {
    serde_json::from_str(json).map_err(|error: serde_json::Error| error.to_string())
}

pub fn decode_string_set(json: &str) -> Result<BTreeSet<String>, String> {
    serde_json::from_str::<Vec<String>>(json)
        .map(|items| items.into_iter().collect())
        .map_err(|error: serde_json::Error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, updated_at: f64) -> SessionRow {
        SessionRow {
            session_id: id.to_string(),
            updated_at,
            turn_started_at: None,
            running: false,
            blank: false,
            agent_available: true,
            cwd: Some("/Users/you/project".to_string()),
            parent_session_id: None,
            origin: None,
            source: None,
            title: None,
            model: None,
            context: None,
            content_revision: None,
            provenance: None,
        }
    }

    fn workspace(id: &str, title: &str, session_ids: Option<Vec<&str>>) -> WorkspaceRow {
        WorkspaceRow {
            workspace_id: id.to_string(),
            path: format!("/Users/you/{id}"),
            title: title.to_string(),
            session_ids: session_ids.map(|ids| ids.into_iter().map(str::to_string).collect()),
            engine: None,
        }
    }

    fn index(sessions: Vec<SessionRow>) -> SessionIndex {
        SessionIndex {
            host_id: "host-1".to_string(),
            sessions,
            titles: BTreeMap::new(),
            workspaces: None,
            updated_at: -978306200.0,
            historical_sessions: None,
            catalog_cursor: None,
        }
    }

    #[test]
    fn legacy_merge_keeps_newest_known_fields_and_archived_rows() {
        let base = index(vec![
            SessionRow {
                cwd: Some("/old".to_string()),
                title: Some("Keep me".to_string()),
                context: Some(serde_json::json!({"window": 100})),
                turn_started_at: Some(7.0),
                ..row("s1", 100.0)
            },
            row("s2", 90.0),
        ]);
        let mut base = base;
        base.titles.insert("s1".to_string(), "Keep me".to_string());
        base.historical_sessions = Some(vec![row("archived", 50.0)]);
        base.catalog_cursor = Some("sc1".to_string());
        let legacy = vec![
            SessionRow {
                running: true,
                cwd: Some("   ".to_string()),
                title: Some(String::new()),
                ..row("s1", 200.0)
            },
            row("new", 300.0),
            row("archived", 999.0),
        ];
        let merged = merging_legacy(&base, legacy, None, -978305200.0);
        let ids: Vec<&str> = merged
            .sessions
            .iter()
            .map(|r| r.session_id.as_str())
            .collect();
        assert_eq!(ids, ["new", "s1", "s2"]);
        let s1 = &merged.sessions[1];
        assert!(s1.running);
        assert_eq!(s1.cwd.as_deref(), Some("/old"));
        assert_eq!(s1.title.as_deref(), Some("Keep me"));
        assert_eq!(s1.turn_started_at, Some(7.0));
        assert_eq!(merged.updated_at, -978305200.0);
        assert_eq!(
            merged
                .historical_sessions
                .as_ref()
                .unwrap()
                .first()
                .unwrap()
                .updated_at,
            50.0
        );
        let noop = merging_legacy(&merged, vec![row("archived", 1000.0)], None, -978304200.0);
        assert_eq!(noop, merged);
    }

    #[test]
    fn legacy_list_retires_only_when_it_covers_stored_rows() {
        let mut base = index(vec![row("dsh:keep", 30.0), row("dsh:other", 10.0)]);
        base.workspaces = Some(vec![workspace(
            "w1",
            "DSH",
            Some(vec!["dsh:keep", "dsh:other"]),
        )]);
        let applied = applying_legacy_list(
            &base,
            vec![row("dsh:keep", 40.0)],
            Some("dsh"),
            -978305200.0,
        );
        assert_eq!(applied.sessions.len(), 1);
        assert_eq!(applied.sessions[0].session_id, "dsh:keep");
        assert_eq!(applied.historical_sessions.as_ref().unwrap().len(), 1);
        assert_eq!(
            applied.historical_sessions.as_ref().unwrap()[0].session_id,
            "dsh:other"
        );
        assert_eq!(
            applied.workspaces.as_ref().unwrap()[0]
                .session_ids
                .as_deref(),
            Some(&["dsh:keep".to_string()][..])
        );

        let short = applying_legacy_list(&base, vec![row("fresh", 60.0)], None, -978305200.0);
        assert_eq!(short.sessions.len(), 3);
        let empty = applying_legacy_list(&base, vec![], None, -978305200.0);
        assert_eq!(empty, base);
    }

    #[test]
    fn archive_moves_row_and_membership() {
        let mut base = index(vec![row("a", 20.0), row("b", 10.0)]);
        base.titles.insert("a".to_string(), "A".to_string());
        base.workspaces = Some(vec![
            workspace("w1", "One", Some(vec!["a", "b"])),
            workspace("w2", "Two", None),
        ]);
        let archived = archiving(&base, "a", -978305200.0);
        assert_eq!(archived.sessions.len(), 1);
        assert_eq!(
            archived.historical_sessions.as_ref().unwrap()[0].session_id,
            "a"
        );
        assert_eq!(
            archived.workspaces.as_ref().unwrap()[0]
                .session_ids
                .as_deref(),
            Some(&["b".to_string()][..])
        );
        assert!(archived.workspaces.as_ref().unwrap()[1]
            .session_ids
            .is_none());
        assert_eq!(archived.updated_at, -978305200.0);
        assert_eq!(archiving(&archived, "a", -978304200.0), archived);
    }

    #[test]
    fn catalog_reset_replaces_and_retains_old_active() {
        let mut base = index(vec![row("a", 30.0), row("b", 20.0)]);
        base.titles.insert("a".to_string(), "A".to_string());
        base.workspaces = Some(vec![workspace("w1", "One", Some(vec!["a"]))]);
        base.historical_sessions = Some(vec![SessionRow {
            cwd: Some("/historic-c".to_string()),
            source: Some("codex_desktop".to_string()),
            title: Some("Old C".to_string()),
            ..row("c", 1.0)
        }]);
        base.catalog_cursor = Some("sc1.old.1".to_string());
        let result = SessionCatalogResult {
            cursor: Some("sc1.new.2".to_string()),
            complete: true,
            reset: true,
            items: vec![
                SessionRow {
                    cwd: Some("  ".to_string()),
                    ..row("c", 50.0)
                },
                SessionRow {
                    title: Some("D".to_string()),
                    ..row("d", 50.0)
                },
            ],
            workspace_items: vec![workspace("w3", "Three", Some(vec!["d"]))],
            retired_session_ids: vec![],
            removed_workspace_ids: vec![],
        };
        let applied = applying_catalog(&base, &result, None, -978305200.0);
        let ids: Vec<&str> = applied
            .sessions
            .iter()
            .map(|r| r.session_id.as_str())
            .collect();
        assert_eq!(ids, ["c", "d"]);
        let historical: Vec<&str> = applied
            .historical_sessions
            .as_ref()
            .unwrap()
            .iter()
            .map(|r| r.session_id.as_str())
            .collect();
        assert_eq!(historical, ["a", "b"]);
        assert_eq!(applied.sessions[0].cwd.as_deref(), Some("/historic-c"));
        assert_eq!(applied.sessions[0].title.as_deref(), Some("Old C"));
        assert_eq!(applied.catalog_cursor.as_deref(), Some("sc1.new.2"));
        assert_eq!(applied.titles.get("c").map(String::as_str), Some("Old C"));
        assert_eq!(applied.titles.get("d").map(String::as_str), Some("D"));
    }

    #[test]
    fn authoritative_catalog_clears_unreported_content_revision() {
        let mut base = index(vec![SessionRow {
            content_revision: Some("rev-a".to_string()),
            ..row("a", 10.0)
        }]);
        base.catalog_cursor = Some("sc1.old.1".to_string());
        let result = SessionCatalogResult {
            cursor: Some("sc1.new.2".to_string()),
            complete: true,
            reset: false,
            items: vec![row("a", 20.0)],
            workspace_items: vec![],
            retired_session_ids: vec![],
            removed_workspace_ids: vec![],
        };
        let applied = applying_catalog(&base, &result, None, -978305200.0);
        assert!(applied.sessions[0].content_revision.is_none());
    }

    #[test]
    fn empty_nonreset_delta_only_advances_cursor() {
        let mut base = index(vec![row("a", 10.0)]);
        base.catalog_cursor = Some("sc1.current.2".to_string());
        let same = SessionCatalogResult {
            cursor: Some("sc1.current.2".to_string()),
            complete: true,
            reset: false,
            items: vec![],
            workspace_items: vec![],
            retired_session_ids: vec![],
            removed_workspace_ids: vec![],
        };
        assert_eq!(applying_catalog(&base, &same, None, -978305200.0), base);
        let next = SessionCatalogResult {
            cursor: Some("sc1.current.3".to_string()),
            ..same
        };
        let advanced = applying_catalog(&base, &next, None, -978305200.0);
        assert_eq!(advanced.catalog_cursor.as_deref(), Some("sc1.current.3"));
        assert_eq!(advanced.updated_at, -978305200.0);
        assert_eq!(advanced.sessions, base.sessions);
    }

    #[test]
    fn scoped_catalog_cursor_migration_filters_rows_workspaces_and_cursor() {
        let mut base = index(vec![row("dsh:active", 20.0), row("claude:active", 10.0)]);
        base.workspaces = Some(vec![
            workspace("dsh:w", "DSH", Some(vec!["dsh:active"])),
            workspace("claude:w", "Claude", Some(vec![])),
            workspace("bare:w", "Bare", Some(vec![])),
        ]);
        base.historical_sessions = Some(vec![
            row("dsh:active", 99.0),
            row("dsh:old", 5.0),
            row("claude:old", 4.0),
        ]);
        let scoped_sessions = scope_sessions(base.sessions.clone(), Some("dsh"));
        assert_eq!(
            scoped_sessions
                .iter()
                .map(|r| r.session_id.as_str())
                .collect::<Vec<_>>(),
            ["dsh:active"]
        );
        let scoped_workspaces = scope_workspaces(base.workspaces.clone().unwrap(), Some("dsh"));
        assert_eq!(
            scoped_workspaces
                .iter()
                .map(|w| w.workspace_id.as_str())
                .collect::<Vec<_>>(),
            ["dsh:w", "bare:w"]
        );
    }

    #[test]
    fn legacy_workspace_membership_preserves_known_members() {
        let fresh = vec![
            workspace("w1", "One", Some(vec![])),
            workspace("w2", "Two", Some(vec!["c"])),
        ];
        let current = Some(vec![
            workspace("w1", "One", Some(vec!["a", "b", "c"])),
            workspace("gone", "Gone", Some(vec!["a"])),
        ]);
        let listed: BTreeSet<String> = ["c".to_string()].into_iter().collect();
        let retained: BTreeSet<String> = ["a", "b", "c"].into_iter().map(str::to_string).collect();
        let merged = merge_legacy_workspace_membership(fresh, current, &listed, &retained);
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merged[0].session_ids.as_deref(),
            Some(&["a".to_string(), "b".to_string()][..])
        );
        assert_eq!(
            merged[1].session_ids.as_deref(),
            Some(&["c".to_string()][..])
        );
    }
}
