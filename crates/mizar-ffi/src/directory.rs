//! Session and workspace directory bridge for `MizarKit`.
//!
//! The shell encodes `SessionIndex`, `SessionCatalogResult`, and workspace rows
//! with its 1.0.4 JSON shapes; the merge rules run in `mizar-session`.

use mizar_session::{
    applying_catalog, applying_legacy_list, archiving, decode_catalog, decode_index, decode_rows,
    decode_string_set, decode_workspaces, encode_index, encode_rows, encode_workspaces,
    merge_legacy_workspace_membership, merging_legacy, scope_sessions, scope_workspaces,
    WorkspaceRow,
};

pub(crate) fn merge_legacy_json(
    index_json: &str,
    legacy_json: &str,
    agent_id: Option<&str>,
    at_reference_seconds: f64,
) -> Result<String, String> {
    let index = decode_index(index_json)?;
    let legacy = decode_rows(legacy_json)?;
    let merged = merging_legacy(&index, legacy, agent_id, at_reference_seconds);
    encode_index(&merged)
}

pub(crate) fn apply_legacy_list_json(
    index_json: &str,
    legacy_json: &str,
    agent_id: Option<&str>,
    at_reference_seconds: f64,
) -> Result<String, String> {
    let index = decode_index(index_json)?;
    let legacy = decode_rows(legacy_json)?;
    let applied = applying_legacy_list(&index, legacy, agent_id, at_reference_seconds);
    encode_index(&applied)
}

pub(crate) fn archive_json(
    session_id: &str,
    index_json: &str,
    at_reference_seconds: f64,
) -> Result<String, String> {
    let index = decode_index(index_json)?;
    let archived = archiving(&index, session_id, at_reference_seconds);
    encode_index(&archived)
}

pub(crate) fn apply_catalog_json(
    result_json: &str,
    index_json: &str,
    agent_id: Option<&str>,
    at_reference_seconds: f64,
) -> Result<String, String> {
    let index = decode_index(index_json)?;
    let result = decode_catalog(result_json)?;
    let applied = applying_catalog(&index, &result, agent_id, at_reference_seconds);
    encode_index(&applied)
}

pub(crate) fn scope_sessions_json(
    rows_json: &str,
    agent_id: Option<&str>,
) -> Result<String, String> {
    let rows = decode_rows(rows_json)?;
    encode_rows(&scope_sessions(rows, agent_id))
}

pub(crate) fn scope_workspaces_json(
    rows_json: &str,
    agent_id: Option<&str>,
) -> Result<String, String> {
    let rows = decode_workspaces(rows_json)?;
    encode_workspaces(&scope_workspaces(rows, agent_id))
}

pub(crate) fn merge_legacy_workspace_membership_json(
    fresh_json: &str,
    current_json: Option<&str>,
    listed_json: &str,
    retained_json: &str,
) -> Result<String, String> {
    let fresh: Vec<WorkspaceRow> = decode_workspaces(fresh_json)?;
    let current = match current_json {
        Some(text) => Some(decode_workspaces(text)?),
        None => None,
    };
    let listed = decode_string_set(listed_json)?;
    let retained = decode_string_set(retained_json)?;
    let merged = merge_legacy_workspace_membership(fresh, current, &listed, &retained);
    encode_workspaces(&merged)
}
