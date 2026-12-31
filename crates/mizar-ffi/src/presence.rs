//! Engine presence ordering and merge rules from `HostEnginePresence.swift`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use mizar_protocol::{parse_json, JsonValue};

use crate::FfiError;

type Row = BTreeMap<String, JsonValue>;

#[derive(Default)]
struct State {
    rows: BTreeMap<String, Row>,
    last_event: BTreeMap<String, u64>,
    last_snapshot: u64,
    clock: u64,
}

#[derive(uniffi::Object)]
pub struct HostEnginePresenceCore {
    inner: Mutex<State>,
}

#[uniffi::export]
impl HostEnginePresenceCore {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(State::default()),
        }
    }

    pub fn reset(&self) {
        let mut state = lock(&self.inner);
        state.clock = state.clock.wrapping_add(1);
        state.last_snapshot = state.clock;
        state.rows.clear();
        state.last_event.clear();
    }

    pub fn begin_snapshot(&self) -> u64 {
        let mut state = lock(&self.inner);
        state.clock = state.clock.wrapping_add(1);
        state.clock
    }

    pub fn apply_event(&self, status_json: String) -> Result<String, FfiError> {
        let root = parse_json(&status_json).map_err(|_| FfiError::BadPayload)?;
        let JsonValue::Object(status) = root else {
            return Err(FfiError::BadPayload);
        };
        let engine = match status.get("engine").or_else(|| status.get("id")) {
            Some(JsonValue::String(engine)) => engine.clone(),
            _ => return Err(FfiError::BadPayload),
        };
        let mut state = lock(&self.inner);
        state.clock = state.clock.wrapping_add(1);
        let clock = state.clock;
        state.last_event.insert(engine.clone(), clock);
        let previous = state.rows.get(&engine).cloned().unwrap_or_default();
        let row = merge_event(&engine, &status, &previous);
        state.rows.insert(engine, row.clone());
        Ok(JsonValue::Object(row).to_json())
    }

    pub fn apply_snapshot(&self, engines_json: String, started_at: u64) -> Result<(), FfiError> {
        let root = parse_json(&engines_json).map_err(|_| FfiError::BadPayload)?;
        let JsonValue::Array(engines) = root else {
            return Err(FfiError::BadPayload);
        };
        let mut rows = BTreeMap::new();
        for value in engines {
            let JsonValue::Object(row) = value else {
                return Err(FfiError::BadPayload);
            };
            let Some(JsonValue::String(id)) = row.get("id") else {
                return Err(FfiError::BadPayload);
            };
            rows.insert(id.clone(), row);
        }
        let mut state = lock(&self.inner);
        if started_at < state.last_snapshot {
            return Ok(());
        }
        state.last_snapshot = started_at;
        let event_rows: BTreeMap<String, Row> = state
            .rows
            .iter()
            .filter(|(id, _)| state.last_event.get(*id).copied().unwrap_or(0) > started_at)
            .map(|(id, row)| (id.clone(), row.clone()))
            .collect();
        let snapshot_ids: BTreeSet<String> = rows.keys().cloned().collect();
        let mut next = BTreeMap::new();
        for (id, snapshot) in rows {
            let row = if let Some(event) = event_rows.get(&id) {
                merge_event_over_snapshot(event, &snapshot)
            } else {
                snapshot
            };
            next.insert(id, row);
        }
        for (id, event) in event_rows {
            if !snapshot_ids.contains(&id) {
                next.insert(id, event);
            }
        }
        state.rows = next;
        Ok(())
    }

    pub fn engines_json(&self) -> String {
        let state = lock(&self.inner);
        let rows: Vec<JsonValue> = state
            .rows
            .values()
            .cloned()
            .map(JsonValue::Object)
            .collect();
        JsonValue::Array(rows).to_json()
    }
}

impl Default for HostEnginePresenceCore {
    fn default() -> Self {
        Self::new()
    }
}

fn lock(mutex: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn present<'a>(map: &'a BTreeMap<String, JsonValue>, key: &str) -> Option<&'a JsonValue> {
    match map.get(key) {
        Some(JsonValue::Null) | None => None,
        Some(value) => Some(value),
    }
}

fn merge_event(engine: &str, status: &BTreeMap<String, JsonValue>, previous: &Row) -> Row {
    let mut row = Row::new();
    row.insert("id".into(), JsonValue::String(engine.to_string()));
    if let Some(label) = previous.get("label") {
        row.insert("label".into(), label.clone());
    }
    for key in ["connected", "engaged", "available", "configured", "detail"] {
        if let Some(value) = present(status, key) {
            row.insert(key.into(), value.clone());
        } else if let Some(value) = present(previous, key) {
            row.insert(key.into(), value.clone());
        }
    }
    let event_attachments = status.get("capabilities").and_then(|value| match value {
        JsonValue::Object(cap) => present(cap, "attachments").cloned(),
        _ => None,
    });
    if let Some(value) = event_attachments.or_else(|| present(previous, "attachments").cloned()) {
        row.insert("attachments".into(), value);
    }
    if let Some(capabilities) = previous.get("capabilities") {
        row.insert("capabilities".into(), capabilities.clone());
    }
    row
}

fn merge_event_over_snapshot(event: &Row, snapshot: &Row) -> Row {
    let mut row = Row::new();
    let id = snapshot
        .get("id")
        .cloned()
        .unwrap_or_else(|| JsonValue::String(String::new()));
    row.insert("id".into(), id);
    if let Some(label) = present(snapshot, "label").or_else(|| present(event, "label")) {
        row.insert("label".into(), label.clone());
    }
    for key in ["connected", "engaged", "available", "configured", "detail"] {
        if let Some(value) = present(event, key).or_else(|| present(snapshot, key)) {
            row.insert(key.into(), value.clone());
        }
    }
    if let Some(value) = present(event, "attachments").or_else(|| present(snapshot, "attachments"))
    {
        row.insert("attachments".into(), value.clone());
    }
    if let Some(value) =
        present(snapshot, "capabilities").or_else(|| present(event, "capabilities"))
    {
        row.insert("capabilities".into(), value.clone());
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_merges_over_snapshot_and_late_snapshot_is_ordered() {
        let core = HostEnginePresenceCore::new();
        let token = core.begin_snapshot();
        core.apply_snapshot(
            r#"[{"id":"claude","label":"Claude Code","connected":true,"capabilities":{"queue":{"supported":false}}}]"#.into(),
            token,
        )
        .expect("snapshot");
        let offline = core
            .apply_event(r#"{"engine":"claude","connected":true,"engaged":false,"capabilities":{"attachments":false}}"#.into())
            .expect("event");
        assert!(offline.contains("\"label\":\"Claude Code\""));
        assert!(offline.contains("\"engaged\":false"));
        assert!(offline.contains("\"queue\""));
        assert!(offline.contains("\"attachments\":false"));
        let late = core.begin_snapshot();
        core.apply_event(
            r#"{"engine":"codex","engaged":true,"capabilities":{"attachments":false}}"#.into(),
        )
        .expect("event");
        core.apply_snapshot(r#"[{"id":"claude","label":"old"}]"#.into(), late)
            .expect("snapshot");
        let engines = core.engines_json();
        assert!(engines.contains("\"id\":\"claude\""));
        assert!(engines.contains("\"id\":\"codex\""));
        assert!(engines.contains("\"engaged\":true"));
    }
}
