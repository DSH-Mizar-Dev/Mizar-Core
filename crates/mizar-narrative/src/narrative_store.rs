//! Coarse-grained in-memory narrative state owner ported from iOS `AppModel`.
//!
//! `NarrativeStore` owns the per-session `NarrativeState` dictionary that
//! `AppModel.narrativeStates` keeps in Swift. Event reduction, segment merging,
//! and liveness stay in [`NarrativeReducer`] and [`NarrativeFlow`]; this module
//! only owns the orchestration around them:
//!
//! - priming a session from a cached conversation page,
//! - inserting and dropping local-pending optimistic rows,
//! - absorbing update, snapshot, and answer events,
//! - the Live Activity focus line, delegation provenance, and liveness queries.
//!
//! The store uses interior mutability and is `Send + Sync`. JSON methods accept
//! the existing 1.0.4 cache/event shapes and return JSON for FFI boundaries.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use mizar_protocol::{parse_json, JsonValue};

use crate::codec::DecodeError;
use crate::flow::{ConversationTurn, NarrativeFlow};
use crate::models::{
    DelegationProvenance, NarrativeAnswerEvent, NarrativeEvent, NarrativePhase, NarrativeState,
    NarrativeUpdateEvent, SessionNarrativeSnapshot, TurnNarrativeSegment,
};
use crate::reducer::NarrativeReducer;

/// Prefix that marks a locally inserted optimistic process row.
pub const LOCAL_PENDING_PREFIX: &str = "local-pending-";

/// How far a server row may have started before a local placeholder and still
/// cover it.
pub const LOCAL_PENDING_COVER_SLACK_MS: i64 = 1_500;

/// Focus shown under a bubble immediately after sending, before the host speaks.
pub const OPTIMISTIC_FOCUS: &str = "Understanding your request…";

/// The flags returned by [`NarrativeStore::absorb`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NarrativeAbsorbResult {
    /// True when the open conversation should reload its message log now.
    pub refresh_conversation: bool,
    /// True when the stored state value changed.
    pub changed: bool,
    /// The session's state after the event was folded in.
    pub state: NarrativeState,
}

impl NarrativeAbsorbResult {
    pub fn to_value(&self) -> JsonValue {
        let mut object = BTreeMap::new();
        object.insert(
            "refreshConversation".to_string(),
            JsonValue::Bool(self.refresh_conversation),
        );
        object.insert("changed".to_string(), JsonValue::Bool(self.changed));
        object.insert("state".to_string(), self.state.to_value());
        JsonValue::Object(object)
    }

    pub fn to_json(&self) -> String {
        self.to_value().to_json()
    }
}

/// The in-memory owner of every session's narrative state.
#[derive(Debug, Default)]
pub struct NarrativeStore {
    states: Mutex<BTreeMap<String, NarrativeState>>,
}

impl NarrativeStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, NarrativeState>> {
        self.states
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Number of sessions currently held in memory.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether no session is held in memory.
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// The state for one session. An unknown session is an empty state, not an
    /// error.
    pub fn state(&self, session_id: &str) -> NarrativeState {
        self.lock()
            .get(session_id)
            .cloned()
            .unwrap_or_else(|| NarrativeState::new(session_id))
    }

    /// The session state as the 1.0.4 cache JSON shape.
    pub fn state_json(&self, session_id: &str) -> String {
        self.state(session_id).to_value().to_json()
    }

    /// All stored session states as `{"<sessionId>": <NarrativeState>, ...}`.
    pub fn snapshot_json(&self) -> String {
        let states = self.lock();
        let map = states
            .iter()
            .map(|(session_id, state)| (session_id.clone(), state.to_value()))
            .collect();
        JsonValue::Object(map).to_json()
    }

    /// Paint cached rows immediately.
    ///
    /// An empty in-memory state takes the cached segments and provenance. A
    /// non-empty state merges the cached segments with memory through
    /// [`NarrativeFlow::union`], where memory wins on a shared id, and fills
    /// provenance only when memory has none.
    pub fn prime(
        &self,
        session_id: &str,
        cached_segments: Option<Vec<TurnNarrativeSegment>>,
        cached_provenance: Option<DelegationProvenance>,
    ) -> NarrativeState {
        if session_id.is_empty() {
            return self.state(session_id);
        }
        let mut states = self.lock();
        let mut current = states
            .get(session_id)
            .cloned()
            .unwrap_or_else(|| NarrativeState::new(session_id));
        let memory_empty =
            current.revision == 0 && current.segments.is_empty() && current.answers.is_empty();
        if memory_empty {
            current.segments = cached_segments.unwrap_or_default();
            current.provenance = cached_provenance;
            current
                .segments
                .sort_by(TurnNarrativeSegment::reading_order);
            states.insert(session_id.to_string(), current.clone());
            return current;
        }
        if let Some(merged) = NarrativeFlow::union(
            cached_segments.as_deref(),
            Some(current.segments.as_slice()),
        ) {
            let mut ordered = NarrativeState::new(session_id);
            ordered.segments = merged;
            current.segments = ordered.ordered_segments();
        }
        if current.provenance.is_none() {
            current.provenance = cached_provenance;
        }
        states.insert(session_id.to_string(), current.clone());
        current
    }

    /// [`Self::prime`] with the cached page encoded as JSON.
    ///
    /// `cached_json` accepts `null`, an array of segments, or an object carrying
    /// `narratives` (cache page shape) or `segments` (state shape) plus optional
    /// `provenance`. Returns the primed state JSON.
    pub fn prime_json(&self, session_id: &str, cached_json: &str) -> Result<String, DecodeError> {
        if session_id.is_empty() {
            return Ok(self.state_json(session_id));
        }
        let (segments, provenance) = decode_cached_narrative(cached_json)?;
        let state = self.prime(session_id, segments, provenance);
        Ok(state.to_value().to_json())
    }

    /// Add the local-pending row shown the moment the operator sends.
    ///
    /// `token` is the UUID or unique suffix; the segment id is
    /// `local-pending-<16-digit-zero-padded-now_ms>-<token>`. An empty session
    /// id is ignored.
    pub fn begin_optimistic(&self, session_id: &str, now_ms: i64, token: &str) -> NarrativeState {
        self.begin_optimistic_with_focus(session_id, now_ms, token, OPTIMISTIC_FOCUS)
    }

    /// [`Self::begin_optimistic`] with a shell-localized focus sentence.
    ///
    /// An empty `focus` falls back to [`OPTIMISTIC_FOCUS`].
    pub fn begin_optimistic_with_focus(
        &self,
        session_id: &str,
        now_ms: i64,
        token: &str,
        focus: &str,
    ) -> NarrativeState {
        if session_id.is_empty() {
            return self.state(session_id);
        }
        let focus = if focus.is_empty() {
            OPTIMISTIC_FOCUS
        } else {
            focus
        };
        let mut states = self.lock();
        let mut state = states
            .get(session_id)
            .cloned()
            .unwrap_or_else(|| NarrativeState::new(session_id));
        state.segments.push(TurnNarrativeSegment {
            segment_id: format!("{LOCAL_PENDING_PREFIX}{now_ms:016}-{token}"),
            turn: None,
            anchor_seq: None,
            phase: NarrativePhase::Starting,
            phase_label: None,
            focus: focus.to_string(),
            summary: None,
            started_at: now_ms,
            ended_at: None,
            thinking: None,
            items: Vec::new(),
        });
        state.segments.sort_by(TurnNarrativeSegment::reading_order);
        states.insert(session_id.to_string(), state.clone());
        state
    }

    /// [`Self::begin_optimistic`] returning the updated state JSON.
    pub fn begin_optimistic_json(&self, session_id: &str, now_ms: i64, token: &str) -> String {
        self.begin_optimistic(session_id, now_ms, token)
            .to_value()
            .to_json()
    }

    /// Fold one push or snapshot into the session it names.
    pub fn absorb(&self, event: NarrativeEvent) -> NarrativeAbsorbResult {
        let session_id = event_session_id(&event).to_string();
        if session_id.is_empty() {
            return NarrativeAbsorbResult {
                refresh_conversation: false,
                changed: false,
                state: NarrativeState::new(session_id),
            };
        }
        let mut states = self.lock();
        let before = states
            .get(&session_id)
            .cloned()
            .unwrap_or_else(|| NarrativeState::new(&session_id));
        let mut state = before.clone();
        let mut refresh_conversation = false;
        match event {
            NarrativeEvent::Update(update) => {
                let segment_id = update.segment.segment_id.clone();
                let update_is_live = update.segment.is_live();
                let revision_ok = update.revision >= state.revision;
                let previous = state
                    .segments
                    .iter()
                    .find(|segment| segment.segment_id == segment_id);
                let previous_none = previous.is_none();
                let previous_is_live = previous.map(TurnNarrativeSegment::is_live).unwrap_or(false);
                let reduced = NarrativeReducer::reduce(state, NarrativeEvent::Update(update));
                let applied = reduced
                    .segments
                    .iter()
                    .any(|segment| segment.segment_id == segment_id);
                state = reduced;
                if previous_none && applied {
                    state.segments =
                        dropping_oldest_local_pending(std::mem::take(&mut state.segments));
                }
                // A new segment is a desktop turn that just opened. A live row
                // that settles is the turn that just finished. Either one pulls
                // the message log now instead of waiting for a poll.
                if revision_ok
                    && applied
                    && (previous_none || (previous_is_live && !update_is_live))
                {
                    refresh_conversation = true;
                }
            }
            NarrativeEvent::Snapshot(snapshot) => {
                let locals: Vec<TurnNarrativeSegment> = state
                    .segments
                    .iter()
                    .filter(|segment| is_local_pending(segment))
                    .cloned()
                    .collect();
                state = NarrativeReducer::reduce(state, NarrativeEvent::Snapshot(snapshot));
                state.segments = restoring_uncovered_locals(&locals, &state.segments);
                state.segments.sort_by(TurnNarrativeSegment::reading_order);
            }
            NarrativeEvent::Answer(answer) => {
                let is_final = answer.r#final;
                state = NarrativeReducer::reduce(state, NarrativeEvent::Answer(answer));
                if is_final {
                    refresh_conversation = true;
                }
            }
        }
        let changed = state != before;
        states.insert(session_id, state.clone());
        NarrativeAbsorbResult {
            refresh_conversation,
            changed,
            state,
        }
    }

    /// [`Self::absorb`] taking and returning JSON.
    ///
    /// The input event uses the tagged shape produced by the existing FFI
    /// decoder: `{"kind":"update"|"answer"|"snapshot","event":{...}}`. The
    /// result is `{"refreshConversation":bool,"changed":bool,"state":{...}}`.
    pub fn absorb_json(&self, event_json: &str) -> Result<String, DecodeError> {
        let event = parse_tagged_event(event_json)?;
        Ok(self.absorb(event).to_json())
    }

    /// The sentence under the active row, for a Live Activity focus line.
    ///
    /// The last live segment in reading order wins, else the last segment. A
    /// live row reads `focus`; a settled row reads `summary` then `focus`.
    /// Whitespace is trimmed and an empty result becomes `None`.
    pub fn live_focus(&self, session_id: &str) -> Option<String> {
        let states = self.lock();
        let state = states.get(session_id)?;
        let ordered = state.ordered_segments();
        let segment = ordered
            .iter()
            .rev()
            .find(|segment| segment.is_live())
            .or_else(|| ordered.last())?;
        let raw = if segment.is_live() {
            segment.focus.as_str()
        } else {
            segment.summary.as_deref().unwrap_or(segment.focus.as_str())
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    /// Lineage for a delegated session, when this phone has any.
    pub fn provenance(&self, session_id: &str) -> Option<DelegationProvenance> {
        self.lock()
            .get(session_id)
            .and_then(|state| state.provenance.clone())
    }

    /// [`Self::provenance`] as JSON, or `"null"` when absent.
    pub fn provenance_json(&self, session_id: &str) -> String {
        match self.provenance(session_id) {
            Some(provenance) => provenance.to_value().to_json(),
            None => "null".to_string(),
        }
    }

    /// Whether the session still has genuine in-flight narrative work.
    ///
    /// `latest_turn` and `session_running` are the caller's conversation
    /// context; pass `None` when it is not known.
    pub fn is_live(
        &self,
        session_id: &str,
        latest_turn: Option<&ConversationTurn>,
        session_running: Option<bool>,
    ) -> bool {
        let state = self.state(session_id);
        NarrativeFlow::is_session_live(&state, latest_turn, session_running)
    }

    /// Drop every session, e.g. when the host connection changes.
    pub fn clear(&self) {
        self.lock().clear();
    }

    /// Drop all state for one session.
    pub fn clear_session(&self, session_id: &str) {
        self.lock().remove(session_id);
    }

    /// Alias for [`Self::clear`].
    pub fn reset(&self) {
        self.clear();
    }
}

/// Whether a segment was inserted locally as an optimistic placeholder.
pub fn is_local_pending(segment: &TurnNarrativeSegment) -> bool {
    segment.segment_id.starts_with(LOCAL_PENDING_PREFIX)
}

/// Remove the oldest local-pending segment, ordered by start time then id.
pub fn dropping_oldest_local_pending(
    segments: Vec<TurnNarrativeSegment>,
) -> Vec<TurnNarrativeSegment> {
    let oldest = segments
        .iter()
        .filter(|segment| is_local_pending(segment))
        .min_by(|left, right| {
            left.started_at
                .cmp(&right.started_at)
                .then_with(|| left.segment_id.cmp(&right.segment_id))
        })
        .map(|segment| segment.segment_id.clone());
    match oldest {
        Some(oldest_id) => segments
            .into_iter()
            .filter(|segment| segment.segment_id != oldest_id)
            .collect(),
        None => segments,
    }
}

/// Put a placeholder back when no server row covers its send.
///
/// A server row covers a local placeholder when it is not local itself and
/// started no more than [`LOCAL_PENDING_COVER_SLACK_MS`] before the placeholder,
/// or any time after. The caller sorts the result.
pub fn restoring_uncovered_locals(
    locals: &[TurnNarrativeSegment],
    segments: &[TurnNarrativeSegment],
) -> Vec<TurnNarrativeSegment> {
    let mut next = segments.to_vec();
    for local in locals {
        let covered = segments.iter().any(|segment| {
            !is_local_pending(segment)
                && segment
                    .started_at
                    .wrapping_add(LOCAL_PENDING_COVER_SLACK_MS)
                    >= local.started_at
        });
        if !covered
            && !next
                .iter()
                .any(|segment| segment.segment_id == local.segment_id)
        {
            next.push(local.clone());
        }
    }
    next
}

fn event_session_id(event: &NarrativeEvent) -> &str {
    match event {
        NarrativeEvent::Update(update) => &update.session_id,
        NarrativeEvent::Answer(answer) => &answer.session_id,
        NarrativeEvent::Snapshot(snapshot) => &snapshot.session_id,
    }
}

fn decode_error(path: impl Into<String>, message: &'static str) -> DecodeError {
    DecodeError {
        path: path.into(),
        message,
    }
}

fn parse_tagged_event(text: &str) -> Result<NarrativeEvent, DecodeError> {
    let root = parse_json(text).map_err(|_| decode_error("<root>", "invalid JSON"))?;
    let JsonValue::Object(object) = root else {
        return Err(decode_error("event", "expected object"));
    };
    let kind = match object.get("kind") {
        Some(JsonValue::String(kind)) => kind.as_str(),
        _ => return Err(decode_error("event.kind", "expected string")),
    };
    let payload = object
        .get("event")
        .ok_or_else(|| decode_error("event.event", "missing field"))?;
    match kind {
        "update" => NarrativeUpdateEvent::from_value(payload).map(NarrativeEvent::Update),
        "answer" => NarrativeAnswerEvent::from_value(payload).map(NarrativeEvent::Answer),
        "snapshot" => SessionNarrativeSnapshot::from_value(payload).map(NarrativeEvent::Snapshot),
        _ => Err(decode_error("event.kind", "unknown narrative event")),
    }
}

type CachedNarrative = (
    Option<Vec<TurnNarrativeSegment>>,
    Option<DelegationProvenance>,
);

fn decode_cached_narrative(text: &str) -> Result<CachedNarrative, DecodeError> {
    let root = parse_json(text).map_err(|_| decode_error("<root>", "invalid JSON"))?;
    match root {
        JsonValue::Null => Ok((None, None)),
        JsonValue::Array(items) => Ok((
            Some(
                items
                    .iter()
                    .map(TurnNarrativeSegment::from_value)
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            None,
        )),
        JsonValue::Object(object) => {
            let segments = match object.get("narratives").or_else(|| object.get("segments")) {
                None | Some(JsonValue::Null) => None,
                Some(JsonValue::Array(items)) => Some(
                    items
                        .iter()
                        .map(TurnNarrativeSegment::from_value)
                        .collect::<Result<Vec<_>, _>>()?,
                ),
                Some(_) => return Err(decode_error("cached.segments", "expected array")),
            };
            let provenance = match object.get("provenance") {
                None | Some(JsonValue::Null) => None,
                Some(value) => Some(DelegationProvenance::from_value(value)?),
            };
            Ok((segments, provenance))
        }
        _ => Err(decode_error("cached", "expected object or array")),
    }
}
