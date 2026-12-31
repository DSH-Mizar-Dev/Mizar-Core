//! Multi-session narrative state owner for the shell.
//!
//! `NarrativeStoreCore` owns the conversation-scoped narrative states,
//! persistence generations and last-published Live Activity focus that used to
//! live in `AppModel`. The shell still performs cache/network I/O and keeps a
//! render-only mirror for SwiftUI; every state transition goes through one
//! coarse call here.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use mizar_narrative::NarrativeStore;
use mizar_protocol::{parse_json, JsonValue};

/// What one narrative mutation changed for the shell.
#[derive(uniffi::Record, Clone, Debug, PartialEq, Eq)]
pub struct NarrativeMutationInfo {
    /// Whether the input named a session/event this store recognizes.
    pub recognized: bool,
    /// The session the mutation named.
    pub session_id: String,
    /// Complete `NarrativeState` JSON after the mutation.
    pub state_json: String,
    /// Whether the open conversation should reload its message log now.
    pub conversation_refresh: bool,
    /// Whether an update or snapshot should schedule a cache write.
    pub persist_needed: bool,
    /// New persistence generation for update/snapshot events; `None` for an
    /// answer or a mutation that does not schedule a cache write.
    pub persist_generation: Option<u64>,
    /// Whether the Live Activity focus sentence changed.
    pub focus_changed: bool,
    /// Current Live Activity focus after the mutation, if any.
    pub focus: Option<String>,
}

struct NarrativeCoreState {
    store: NarrativeStore,
    persist_generations: BTreeMap<String, u64>,
    published_focus: BTreeMap<String, String>,
}

impl NarrativeCoreState {
    fn new() -> Self {
        Self {
            store: NarrativeStore::new(),
            persist_generations: BTreeMap::new(),
            published_focus: BTreeMap::new(),
        }
    }

    fn focus_after(&mut self, session_id: &str) -> (bool, Option<String>) {
        let focus = self.store.live_focus(session_id);
        let text = focus.clone().unwrap_or_default();
        let changed = self
            .published_focus
            .get(session_id)
            .map(|old| old != &text)
            .unwrap_or(true);
        if changed {
            self.published_focus.insert(session_id.to_string(), text);
        }
        (changed, focus)
    }
}

/// The shell's narrative state owner.
#[derive(uniffi::Object)]
pub struct NarrativeStoreCore {
    inner: Mutex<NarrativeCoreState>,
}

#[uniffi::export]
impl NarrativeStoreCore {
    /// An empty store.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(NarrativeCoreState::new()),
        }
    }

    /// The current state for one session; an unknown session is empty state.
    pub fn state_json(&self, session_id: String) -> String {
        lock(&self.inner).store.state_json(&session_id)
    }

    /// Every stored session state keyed by session id.
    pub fn snapshot_json(&self) -> String {
        lock(&self.inner).store.snapshot_json()
    }

    /// Paint cached rows immediately. `cached_json` is `"null"`, a segment
    /// array, or a cache page carrying `narratives`/`segments` and optional
    /// `provenance`. The Swift caller updates its render mirror from this
    /// result; priming does not publish a focus or schedule a cache write.
    pub fn prime(&self, session_id: String, cached_json: String) -> NarrativeMutationInfo {
        let state = lock(&self.inner);
        if session_id.is_empty() {
            return Self::neutral(&session_id, &state.store);
        }
        let _ = state.store.prime_json(&session_id, &cached_json);
        NarrativeMutationInfo {
            recognized: true,
            session_id: session_id.clone(),
            state_json: state.store.state_json(&session_id),
            conversation_refresh: false,
            persist_needed: false,
            persist_generation: None,
            focus_changed: false,
            focus: state.store.live_focus(&session_id),
        }
    }

    /// Insert the optimistic local-pending row and publish its focus change.
    pub fn begin_optimistic(
        &self,
        session_id: String,
        now_ms: i64,
        token: String,
    ) -> NarrativeMutationInfo {
        self.begin_optimistic_with_focus(session_id, now_ms, token, String::new())
    }

    /// [`Self::begin_optimistic`] with a shell-localized focus sentence.
    ///
    /// An empty `focus` falls back to `Understanding your request…`.
    pub fn begin_optimistic_with_focus(
        &self,
        session_id: String,
        now_ms: i64,
        token: String,
        focus: String,
    ) -> NarrativeMutationInfo {
        let mut state = lock(&self.inner);
        if session_id.is_empty() {
            return Self::neutral(&session_id, &state.store);
        }
        state
            .store
            .begin_optimistic_with_focus(&session_id, now_ms, &token, &focus);
        let (focus_changed, focus) = state.focus_after(&session_id);
        NarrativeMutationInfo {
            recognized: true,
            session_id: session_id.clone(),
            state_json: state.store.state_json(&session_id),
            conversation_refresh: false,
            persist_needed: false,
            persist_generation: None,
            focus_changed,
            focus,
        }
    }

    /// Fold one tagged narrative event JSON (`{"kind":...,"event":{...}}`).
    pub fn absorb_event_json(&self, event_json: String) -> NarrativeMutationInfo {
        let mut state = lock(&self.inner);
        let kind = event_kind(&event_json);
        let result = match state.store.absorb_json(&event_json) {
            Ok(result) => result,
            Err(_) => return Self::neutral("", &state.store),
        };
        let parsed = parse_json(&result).ok();
        let Some(JsonValue::Object(object)) = parsed else {
            return Self::neutral("", &state.store);
        };
        let session_id = match object.get("state") {
            Some(JsonValue::Object(fields)) => match fields.get("sessionId") {
                Some(JsonValue::String(id)) => id.clone(),
                _ => String::new(),
            },
            _ => String::new(),
        };
        if session_id.is_empty() {
            return Self::neutral("", &state.store);
        }
        let conversation_refresh = matches!(
            object.get("refreshConversation"),
            Some(JsonValue::Bool(true))
        );
        let persist_event = matches!(kind.as_deref(), Some("update" | "snapshot"));
        let (persist_generation, focus_changed, focus) = if persist_event {
            let next = state
                .persist_generations
                .get(&session_id)
                .copied()
                .unwrap_or(0)
                .wrapping_add(1);
            state.persist_generations.insert(session_id.clone(), next);
            let (changed, focus) = state.focus_after(&session_id);
            (Some(next), changed, focus)
        } else {
            let (changed, focus) = state.focus_after(&session_id);
            (None, changed, focus)
        };
        NarrativeMutationInfo {
            recognized: true,
            session_id: session_id.clone(),
            state_json: state.store.state_json(&session_id),
            conversation_refresh,
            persist_needed: persist_event,
            persist_generation,
            focus_changed,
            focus,
        }
    }

    /// Alias for [`Self::absorb_event_json`] using the prompt's coarse name.
    pub fn absorb_event(&self, event_json: String) -> NarrativeMutationInfo {
        self.absorb_event_json(event_json)
    }

    /// Decode one server narrative push (`narrative.update` / `narrative.answer`)
    /// and fold it into the named session. Unknown names/payloads are ignored.
    pub fn absorb_wire_event(&self, name: String, data_json: String) -> NarrativeMutationInfo {
        let event_json = crate::narrative::decode_event(&name, &data_json);
        if event_json.is_empty() {
            let state = lock(&self.inner);
            return Self::neutral("", &state.store);
        }
        self.absorb_event_json(event_json)
    }

    /// Fold a `session.narrative` snapshot JSON into its session.
    pub fn absorb_snapshot_json(&self, snapshot_json: String) -> NarrativeMutationInfo {
        let wrapped = format!("{{\"kind\":\"snapshot\",\"event\":{snapshot_json}}}");
        self.absorb_event_json(wrapped)
    }

    /// Current cache state for a still-current persistence generation, or an
    /// empty string when a newer mutation replaced that generation.
    pub fn persist_state_json(&self, session_id: String, generation: u64) -> String {
        let state = lock(&self.inner);
        if state.persist_generations.get(&session_id).copied() != Some(generation) {
            return String::new();
        }
        state.store.state_json(&session_id)
    }

    /// The latest persistence generation for a session, if one exists.
    pub fn persist_generation(&self, session_id: String) -> Option<u64> {
        lock(&self.inner)
            .persist_generations
            .get(&session_id)
            .copied()
    }

    /// The current Live Activity focus sentence for one session.
    pub fn live_focus(&self, session_id: String) -> Option<String> {
        lock(&self.inner).store.live_focus(&session_id)
    }

    /// Lineage for a delegated session, as JSON, or `"null"`.
    pub fn provenance_json(&self, session_id: String) -> String {
        lock(&self.inner).store.provenance_json(&session_id)
    }

    /// Alias for [`Self::provenance_json`] with the direct method name.
    pub fn provenance(&self, session_id: String) -> String {
        self.provenance_json(session_id)
    }

    /// Drop every session's memory state and pending generations.
    pub fn clear(&self) {
        let mut state = lock(&self.inner);
        state.store.clear();
        state.persist_generations.clear();
        state.published_focus.clear();
    }

    /// Drop one session's memory state and pending generation.
    pub fn clear_session(&self, session_id: String) {
        let mut state = lock(&self.inner);
        state.store.clear_session(&session_id);
        state.persist_generations.remove(&session_id);
        state.published_focus.remove(&session_id);
    }

    /// Alias for [`Self::clear`].
    pub fn clear_all(&self) {
        self.clear();
    }

    /// Alias for [`Self::clear_session`].
    pub fn reset_session(&self, session_id: String) {
        self.clear_session(session_id);
    }
}

impl Default for NarrativeStoreCore {
    fn default() -> Self {
        Self::new()
    }
}

impl NarrativeStoreCore {
    fn neutral(session_id: &str, store: &NarrativeStore) -> NarrativeMutationInfo {
        NarrativeMutationInfo {
            recognized: false,
            session_id: session_id.to_string(),
            state_json: store.state_json(session_id),
            conversation_refresh: false,
            persist_needed: false,
            persist_generation: None,
            focus_changed: false,
            focus: store.live_focus(session_id),
        }
    }
}

fn event_kind(event_json: &str) -> Option<String> {
    let value = parse_json(event_json).ok()?;
    let JsonValue::Object(object) = value else {
        return None;
    };
    match object.get("kind") {
        Some(JsonValue::String(kind)) => Some(kind.clone()),
        _ => None,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update_json(session: &str, revision: i64, segment: &str, phase: &str) -> String {
        format!(
            concat!(
                "{{\"kind\":\"update\",\"event\":{{\"sessionId\":\"{}\",",
                "\"revision\":{},\"segment\":{{\"segmentId\":\"{}\",",
                "\"turn\":1,\"anchorSeq\":10,\"phase\":\"{}\",",
                "\"focus\":\"reading\",\"startedAt\":1}}}}}}"
            ),
            session, revision, segment, phase
        )
    }

    #[test]
    fn update_schedules_persist_and_publishes_focus() {
        let core = NarrativeStoreCore::new();
        let info = core.absorb_event_json(update_json("s", 1, "seg", "running"));
        assert!(info.recognized);
        assert_eq!(info.session_id, "s");
        assert_eq!(info.persist_generation, Some(1));
        assert!(info.persist_needed);
        assert!(info.conversation_refresh);
        assert!(info.focus_changed);
        assert_eq!(info.focus.as_deref(), Some("reading"));
        assert_eq!(core.persist_state_json("s".into(), 1), info.state_json);
        assert!(core.persist_state_json("s".into(), 0).is_empty());
    }

    #[test]
    fn answer_does_not_advance_persist_generation() {
        let core = NarrativeStoreCore::new();
        let _ = core.absorb_event_json(update_json("s", 1, "seg", "running"));
        let answer = "{\"kind\":\"answer\",\"event\":{\"sessionId\":\"s\",\"segmentId\":\"seg\",\"turn\":1,\"delta\":\"body\",\"full\":false,\"final\":true}}";
        let info = core.absorb_event_json(answer.into());
        assert!(info.recognized);
        assert_eq!(info.persist_generation, None);
        assert!(!info.persist_needed);
        assert!(info.conversation_refresh);
        assert_eq!(core.persist_generation("s".into()), Some(1));
    }

    #[test]
    fn invalid_events_are_neutral() {
        let core = NarrativeStoreCore::new();
        let info = core.absorb_wire_event("narrative.unknown".into(), "{}".into());
        assert!(!info.recognized);
        assert_eq!(info.persist_generation, None);
        assert!(!info.persist_needed);
        assert!(core
            .state_json("missing".into())
            .contains("\"sessionId\":\"missing\""));
    }

    #[test]
    fn aliases_expose_snapshot_provenance_and_reset() {
        let core = NarrativeStoreCore::new();
        let update = "{\"kind\":\"update\",\"event\":{\"sessionId\":\"s\",\"revision\":1,\"segment\":{\"segmentId\":\"seg\",\"phase\":\"running\",\"focus\":\"reading\",\"startedAt\":1},\"provenance\":{\"delegationId\":\"d1\",\"route\":\"local\",\"callerHostId\":\"h\",\"callerHostName\":\"Phone\",\"callerEngine\":\"local\",\"callerSessionId\":\"c\"}}}";
        let info = core.absorb_event(update.into());
        assert!(info.recognized);
        assert!(info.persist_needed);
        assert_eq!(info.persist_generation, Some(1));
        assert!(core
            .provenance("s".into())
            .contains("\"delegationId\":\"d1\""));
        assert_eq!(core.provenance("missing".into()), "null");
        let snapshot = parse_json(&core.snapshot_json()).unwrap();
        assert!(snapshot.get("s").is_some());
        assert!(snapshot.get("missing").is_none());
        // A second update advances the generation and invalidates the old one.
        let second = core.absorb_event(
            "{\"kind\":\"update\",\"event\":{\"sessionId\":\"s\",\"revision\":2,\"segment\":{\"segmentId\":\"seg\",\"phase\":\"running\",\"focus\":\"still\",\"startedAt\":1}}}".into(),
        );
        assert_eq!(second.persist_generation, Some(2));
        assert!(core.persist_state_json("s".into(), 1).is_empty());
        assert!(!core.persist_state_json("s".into(), 2).is_empty());
        core.reset_session("s".into());
        assert!(core.state_json("s".into()).contains("\"revision\":0"));
        assert!(core.persist_generation("s".into()).is_none());
        assert_eq!(core.snapshot_json(), "{}");
        let _ = core.absorb_event_json(update.into());
        core.clear_all();
        assert_eq!(core.snapshot_json(), "{}");
        assert_eq!(core.live_focus("s".into()), None);
    }

    #[test]
    fn optimistic_focus_follows_the_publication_flag() {
        let core = NarrativeStoreCore::new();
        let info = core.begin_optimistic_with_focus(
            "s".into(),
            1_700_000_000_000,
            "uuid-1".into(),
            "正在理解你的请求…".into(),
        );
        assert!(info.recognized);
        assert!(!info.persist_needed);
        assert_eq!(info.persist_generation, None);
        assert!(info.focus_changed);
        assert_eq!(info.focus.as_deref(), Some("正在理解你的请求…"));
        assert!(info
            .state_json
            .contains("local-pending-0001700000000000-uuid-1"));
        // Same sentence and focus: no republish, even with a new placeholder.
        let second = core.begin_optimistic_with_focus(
            "s".into(),
            1_700_000_001_000,
            "uuid-2".into(),
            "正在理解你的请求…".into(),
        );
        assert!(!second.focus_changed);
        assert_eq!(second.focus.as_deref(), Some("正在理解你的请求…"));
        // The default method uses the English fallback, so that is a change.
        let default_method = core.begin_optimistic("s".into(), 1_700_000_001_500, "uuid-3".into());
        assert!(default_method.focus_changed);
        assert_eq!(
            default_method.focus.as_deref(),
            Some("Understanding your request…")
        );
        // Empty localized focus falls back to the default sentence.
        let fallback = core.begin_optimistic_with_focus(
            "s".into(),
            1_700_000_002_000,
            "uuid-3".into(),
            String::new(),
        );
        assert!(!fallback.focus_changed);
        assert_eq!(
            fallback.focus.as_deref(),
            Some("Understanding your request…")
        );
    }
}
