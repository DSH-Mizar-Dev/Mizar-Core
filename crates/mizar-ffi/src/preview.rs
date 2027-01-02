//! Preview history membership and ordering from `mizar-session`.
//!
//! The shell still owns the `index.json` file and its legacy single-entry
//! migration; this object holds the live per-session ordering and the 50-row
//! cap.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use mizar_protocol::JsonValue;
use mizar_session::{PreviewHistory, PreviewHistoryItem, PreviewTarget};

#[derive(uniffi::Object)]
pub struct PreviewHistoryCore {
    inner: Mutex<PreviewHistory>,
    sessions: Mutex<BTreeSet<String>>,
}

#[uniffi::export]
impl PreviewHistoryCore {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(PreviewHistory::new()),
            sessions: Mutex::new(BTreeSet::new()),
        }
    }

    /// How many opens one session remembers.
    pub fn limit(&self) -> u32 {
        mizar_session::PREVIEW_HISTORY_LIMIT as u32
    }

    /// Record one open. Same id or normalized path moves to the front.
    pub fn remember(
        &self,
        session_id: String,
        host_id: String,
        path: String,
        detail: Option<String>,
        viewed_at_ms: i64,
    ) {
        lock(&self.sessions).insert(session_id.clone());
        lock(&self.inner).remember(
            PreviewTarget {
                session_id,
                host_id,
                path,
                detail,
            },
            viewed_at_ms,
        );
    }

    /// Drop one remembered open. Returns whether a row was removed.
    pub fn remove(&self, id: String, session_id: String) -> bool {
        lock(&self.inner).remove(&id, &session_id)
    }

    /// Forget one session's history. Returns whether it had any rows.
    pub fn clear_session(&self, session_id: String) -> bool {
        let had = {
            let mut history = lock(&self.inner);
            let had = !history.list(&session_id).is_empty();
            history.clear(&session_id);
            had
        };
        lock(&self.sessions).remove(&session_id);
        had
    }

    /// Forget every session.
    pub fn forget_all(&self) {
        lock(&self.inner).forget_all();
        lock(&self.sessions).clear();
    }

    /// Session ids that currently hold at least one remembered open.
    pub fn session_ids(&self) -> Vec<String> {
        lock(&self.sessions).iter().cloned().collect()
    }

    /// Session rows, newest first, as a flat JSON array.
    pub fn list_json(&self, session_id: String) -> String {
        let history = lock(&self.inner);
        let items = history
            .list(&session_id)
            .iter()
            .map(item_to_value)
            .collect();
        JsonValue::Array(items).to_json()
    }

    /// Persistable map built from explicit session ids.
    pub fn map_for_sessions_json(&self, session_ids: Vec<String>) -> String {
        let history = lock(&self.inner);
        let mut map = BTreeMap::new();
        for session_id in session_ids {
            let items: Vec<JsonValue> = history
                .list(&session_id)
                .iter()
                .map(item_to_codable_value)
                .collect();
            if !items.is_empty() {
                map.insert(session_id, JsonValue::Array(items));
            }
        }
        JsonValue::Object(map).to_json()
    }
}

impl Default for PreviewHistoryCore {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn item_to_value(item: &PreviewHistoryItem) -> JsonValue {
    let mut object = BTreeMap::new();
    object.insert(
        "sessionId".into(),
        JsonValue::String(item.target.session_id.clone()),
    );
    object.insert(
        "hostId".into(),
        JsonValue::String(item.target.host_id.clone()),
    );
    object.insert("path".into(), JsonValue::String(item.target.path.clone()));
    object.insert(
        "detail".into(),
        item.target
            .detail
            .as_ref()
            .map(|detail| JsonValue::String(detail.clone()))
            .unwrap_or(JsonValue::Null),
    );
    object.insert("viewedAtMs".into(), JsonValue::Integer(item.viewed_at_ms));
    JsonValue::Object(object)
}

fn item_to_codable_value(item: &PreviewHistoryItem) -> JsonValue {
    let mut file = BTreeMap::new();
    file.insert("path".into(), JsonValue::String(item.target.path.clone()));
    if let Some(detail) = &item.target.detail {
        file.insert("description".into(), JsonValue::String(detail.clone()));
    }
    let mut target = BTreeMap::new();
    target.insert(
        "sessionId".into(),
        JsonValue::String(item.target.session_id.clone()),
    );
    target.insert(
        "hostId".into(),
        JsonValue::String(item.target.host_id.clone()),
    );
    target.insert("file".into(), JsonValue::Object(file));
    let mut object = BTreeMap::new();
    object.insert("target".into(), JsonValue::Object(target));
    // Swift `JSONEncoder` default Date strategy: seconds since 2001-01-01 UTC.
    let reference_seconds = item.viewed_at_ms as f64 / 1000.0 - 978_307_200.0;
    object.insert(
        "viewedAt".into(),
        if reference_seconds.fract() == 0.0 {
            JsonValue::Integer(reference_seconds as i64)
        } else {
            JsonValue::Number(reference_seconds)
        },
    );
    JsonValue::Object(object)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_moves_to_front_and_caps_at_fifty() {
        let store = PreviewHistoryCore::new();
        assert_eq!(store.limit(), 50);
        for index in 0..51 {
            store.remember(
                "s".into(),
                "h".into(),
                format!("f{index}.txt"),
                None,
                index * 1000,
            );
        }
        let json = store.list_json("s".into());
        assert!(json.contains("f50.txt"));
        assert!(!json.contains("f0.txt"));
        store.remember(
            "s".into(),
            "h".into(),
            "f25.txt".into(),
            Some("again".into()),
            0,
        );
        let json = store.list_json("s".into());
        assert!(
            json.contains("\"path\":\"f25.txt\",\"detail\":\"again\"")
                || json.contains("\"detail\":\"again\"")
        );
        assert!(store.remove("h|s|f25.txt".into(), "s".into()));
        assert!(!store.remove("h|s|f25.txt".into(), "s".into()));
        assert!(store.clear_session("s".into()));
        assert_eq!(store.list_json("s".into()), "[]");
    }

    #[test]
    fn codable_map_keeps_swift_keys_and_dates() {
        let store = PreviewHistoryCore::new();
        store.remember("s".into(), "h".into(), "a.md".into(), Some("A".into()), 0);
        let map = store.map_for_sessions_json(vec!["s".into(), "missing".into()]);
        assert!(map.contains("\"file\":{\"description\":\"A\",\"path\":\"a.md\"}"));
        assert!(map.contains("\"viewedAt\":-978307200"));
        assert!(!map.contains("missing"));
    }
}
