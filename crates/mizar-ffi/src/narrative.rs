//! JSON bridge for the narrative reducer and the AppModel live checks.
//!
//! The Swift shell keeps the wire models for rendering, but the reduction,
//! event decoding, union, and liveness decisions run here. Inputs and outputs
//! are the same JSON shapes the 1.0.4 cache already uses.

use std::collections::BTreeMap;

use mizar_narrative::{
    parse_json, AssistantContentEntry, ConversationTurn, NarrativeAction, NarrativeEvent,
    NarrativeFlow, NarrativeReducer, NarrativeState, NarrativeTurnLayoutItem, NarrativeTurnRole,
    TurnLayoutInput, TurnNarrativeSegment,
};
use mizar_protocol::JsonValue;

/// The subset of `ConversationTurn` the liveness rule reads.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct NarrativeTurnRef {
    /// Turn number, when the turn has one.
    pub turn: Option<i64>,
    /// Last continuation number in a folded chain.
    pub last_turn: Option<i64>,
    /// End instant in milliseconds since the Unix epoch.
    pub ended_at_ms: Option<i64>,
    /// True when the end was inferred rather than read from the log.
    pub end_inferred: Option<bool>,
    /// Earliest log position held by the turn's markers.
    pub first_seq: Option<i64>,
    /// Inclusive durable boundary.
    pub end_seq: Option<i64>,
    /// Positions of the turn's prompts and steps.
    pub item_seqs: Vec<i64>,
}

impl NarrativeTurnRef {
    fn as_turn(&self) -> ConversationTurn {
        ConversationTurn {
            turn: self.turn,
            ended_at_ms: self.ended_at_ms,
            end_inferred: self.end_inferred,
            first_seq: self.first_seq,
            end_seq: self.end_seq,
            item_seqs: self.item_seqs.clone(),
        }
    }
}

/// Decode one server narrative push into the tagged event shape.
///
/// An empty result means the name or payload is not a narrative event the
/// shell should apply. The shell ignores it, matching the Swift decoder.
pub(crate) fn decode_event(name: &str, data_json: &str) -> String {
    let Ok(value) = parse_json(data_json) else {
        return String::new();
    };
    let Some(event) = NarrativeReducer::decode(name, &value) else {
        return String::new();
    };
    event_to_json(&event)
}

/// Apply one tagged narrative event to the JSON state.
pub(crate) fn reduce(state_json: &str, event_json: &str) -> Result<String, ()> {
    let state = NarrativeState::from_json(state_json).map_err(|_| ())?;
    let event = event_from_json(event_json).ok_or(())?;
    let next = NarrativeReducer::reduce(state, event);
    Ok(next.to_value().to_json())
}

/// Mark live rows interrupted after the link dropped, keeping the list.
pub(crate) fn mark_link_interrupted(state_json: &str, focus: &str) -> Result<String, ()> {
    let state = NarrativeState::from_json(state_json).map_err(|_| ())?;
    let next = NarrativeReducer::mark_link_interrupted(state, focus);
    Ok(next.to_value().to_json())
}

/// Merge two segment lists. `null` on both sides stays `null`.
pub(crate) fn union(cached_json: &str, fresh_json: &str) -> Result<String, ()> {
    let cached = decode_segments(cached_json)?;
    let fresh = decode_segments(fresh_json)?;
    match NarrativeFlow::union(cached.as_deref(), fresh.as_deref()) {
        Some(segments) => Ok(JsonValue::Array(
            segments
                .iter()
                .map(TurnNarrativeSegment::to_value)
                .collect(),
        )
        .to_json()),
        None => Ok("null".to_string()),
    }
}

/// Whether the state still has genuine in-flight work.
pub(crate) fn is_session_live(
    state_json: &str,
    latest_turn: Option<NarrativeTurnRef>,
    session_running: Option<bool>,
) -> Result<bool, ()> {
    let state = NarrativeState::from_json(state_json).map_err(|_| ())?;
    let turn = latest_turn.map(|value| value.as_turn());
    Ok(NarrativeFlow::is_session_live(
        &state,
        turn.as_ref(),
        session_running,
    ))
}

fn decode_segments(text: &str) -> Result<Option<Vec<TurnNarrativeSegment>>, ()> {
    let root = parse_json(text).map_err(|_| ())?;
    match root {
        JsonValue::Null => Ok(None),
        JsonValue::Array(items) => items
            .iter()
            .map(TurnNarrativeSegment::from_value)
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
            .map_err(|_| ()),
        _ => Err(()),
    }
}

fn event_to_json(event: &NarrativeEvent) -> String {
    let mut object = BTreeMap::new();
    match event {
        NarrativeEvent::Update(update) => {
            object.insert("kind".to_string(), JsonValue::String("update".into()));
            object.insert("event".to_string(), update.to_value());
        }
        NarrativeEvent::Answer(answer) => {
            object.insert("kind".to_string(), JsonValue::String("answer".into()));
            object.insert("event".to_string(), answer.to_value());
        }
        NarrativeEvent::Snapshot(snapshot) => {
            object.insert("kind".to_string(), JsonValue::String("snapshot".into()));
            object.insert("event".to_string(), snapshot.to_value());
        }
    }
    JsonValue::Object(object).to_json()
}

pub(crate) fn event_from_json(text: &str) -> Option<NarrativeEvent> {
    let root = parse_json(text).ok()?;
    let JsonValue::Object(object) = root else {
        return None;
    };
    let kind = match object.get("kind") {
        Some(JsonValue::String(kind)) => kind.as_str(),
        _ => return None,
    };
    let payload = object.get("event")?;
    match kind {
        "update" => mizar_narrative::NarrativeUpdateEvent::from_value(payload)
            .ok()
            .map(NarrativeEvent::Update),
        "answer" => mizar_narrative::NarrativeAnswerEvent::from_value(payload)
            .ok()
            .map(NarrativeEvent::Answer),
        "snapshot" => mizar_narrative::SessionNarrativeSnapshot::from_value(payload)
            .ok()
            .map(NarrativeEvent::Snapshot),
        _ => None,
    }
}

fn require_object(value: &JsonValue) -> Result<&BTreeMap<String, JsonValue>, ()> {
    match value {
        JsonValue::Object(object) => Ok(object),
        _ => Err(()),
    }
}

fn require_string(object: &BTreeMap<String, JsonValue>, key: &'static str) -> Result<String, ()> {
    match object.get(key) {
        Some(JsonValue::String(text)) => Ok(text.clone()),
        _ => Err(()),
    }
}

fn optional_string(object: &BTreeMap<String, JsonValue>, key: &str) -> Option<String> {
    match object.get(key) {
        Some(JsonValue::String(text)) => Some(text.clone()),
        _ => None,
    }
}

fn optional_i64(object: &BTreeMap<String, JsonValue>, key: &str) -> Option<i64> {
    match object.get(key) {
        Some(JsonValue::Integer(value)) => Some(*value),
        _ => None,
    }
}

fn array_of<T>(text: &str, decode: impl Fn(&JsonValue) -> Result<T, ()>) -> Result<Vec<T>, ()> {
    let root = parse_json(text).map_err(|_| ())?;
    match root {
        JsonValue::Array(items) => items.iter().map(decode).collect(),
        _ => Err(()),
    }
}

fn decode_action(value: &JsonValue) -> Result<NarrativeAction, ()> {
    NarrativeAction::from_value(value).map_err(|_| ())
}

fn actions_json(actions: Vec<NarrativeAction>) -> String {
    JsonValue::Array(actions.iter().map(NarrativeAction::to_value).collect()).to_json()
}

pub(crate) fn partition(items_json: &str) -> Result<String, ()> {
    let items = array_of(items_json, decode_action)?;
    let flow = NarrativeFlow::partition(items);
    let mut object = BTreeMap::new();
    object.insert(
        "completedFlow".to_string(),
        JsonValue::Array(
            flow.completed_flow
                .iter()
                .map(NarrativeAction::to_value)
                .collect(),
        ),
    );
    object.insert(
        "activeCluster".to_string(),
        JsonValue::Array(
            flow.active_cluster
                .iter()
                .map(NarrativeAction::to_value)
                .collect(),
        ),
    );
    Ok(JsonValue::Object(object).to_json())
}

pub(crate) fn coalesce(items_json: &str) -> Result<String, ()> {
    let items = array_of(items_json, decode_action)?;
    Ok(actions_json(NarrativeFlow::coalesce(items)))
}

pub(crate) fn present(items_json: &str) -> Result<String, ()> {
    let items = array_of(items_json, decode_action)?;
    let flow = NarrativeFlow::present(items);
    let mut object = BTreeMap::new();
    object.insert(
        "completedFlow".to_string(),
        JsonValue::Array(
            flow.completed_flow
                .iter()
                .map(NarrativeAction::to_value)
                .collect(),
        ),
    );
    object.insert(
        "activeCluster".to_string(),
        JsonValue::Array(
            flow.active_cluster
                .iter()
                .map(NarrativeAction::to_value)
                .collect(),
        ),
    );
    Ok(JsonValue::Object(object).to_json())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_turn(
    items_json: &str,
    segments_json: &str,
    turn_number: Option<i64>,
    order_seq: Option<i64>,
    next_anchor_seq: Option<i64>,
    claims_unanchored_tail: bool,
    turn_started_at_ms: Option<i64>,
    is_notice_only: bool,
) -> Result<String, ()> {
    let items = array_of(items_json, |value| {
        let object = require_object(value)?;
        let role = match require_string(object, "role")?.as_str() {
            "user" => NarrativeTurnRole::User,
            "assistant" => NarrativeTurnRole::Assistant,
            _ => NarrativeTurnRole::Other,
        };
        Ok(NarrativeTurnLayoutItem {
            id: require_string(object, "id")?,
            seq: optional_i64(object, "seq"),
            role,
        })
    })?;
    let segments = array_of(segments_json, |value| {
        TurnNarrativeSegment::from_value(value).map_err(|_| ())
    })?;
    let input = TurnLayoutInput {
        turn_number,
        order_seq,
        items: &items,
        segments: &segments,
        next_anchor_seq,
        claims_unanchored_tail,
        turn_started_at_ms,
        is_notice_only,
    };
    let layout = NarrativeFlow::layout_turn(&input);
    let rows = layout
        .rows
        .iter()
        .map(|row| {
            let mut object = BTreeMap::new();
            match row {
                mizar_narrative::NarrativeTurnRow::Item { id } => {
                    object.insert("kind".to_string(), JsonValue::String("item".into()));
                    object.insert("id".to_string(), JsonValue::String(id.clone()));
                }
                mizar_narrative::NarrativeTurnRow::Narrative { id, segment_ids } => {
                    object.insert("kind".to_string(), JsonValue::String("narrative".into()));
                    object.insert("id".to_string(), JsonValue::String(id.clone()));
                    object.insert(
                        "segmentIds".to_string(),
                        JsonValue::Array(
                            segment_ids
                                .iter()
                                .map(|id| JsonValue::String(id.clone()))
                                .collect(),
                        ),
                    );
                }
            }
            JsonValue::Object(object)
        })
        .collect();
    let owned = layout
        .owned_segment_ids
        .iter()
        .map(|id| JsonValue::String(id.clone()))
        .collect();
    let mut object = BTreeMap::new();
    object.insert("rows".to_string(), JsonValue::Array(rows));
    object.insert("ownedSegmentIds".to_string(), JsonValue::Array(owned));
    Ok(JsonValue::Object(object).to_json())
}

pub(crate) fn assistant_visibility(
    entries_json: &str,
    defended_ids_json: &str,
) -> Result<String, ()> {
    let entries = array_of(entries_json, |value| {
        let object = require_object(value)?;
        match require_string(object, "kind")?.as_str() {
            "user" => Ok(AssistantContentEntry::User),
            "message" => Ok(AssistantContentEntry::Message {
                id: require_string(object, "id")?,
                seq: optional_i64(object, "seq"),
                text: require_string(object, "text")?,
            }),
            "segment" => {
                let segment_value = object.get("segment").ok_or(())?;
                let segment = TurnNarrativeSegment::from_value(segment_value).map_err(|_| ())?;
                let answer_text = optional_string(object, "answerText");
                Ok(AssistantContentEntry::Segment {
                    segment,
                    answer_text,
                })
            }
            _ => Err(()),
        }
    })?;
    let defended: Vec<String> = array_of(defended_ids_json, |value| match value {
        JsonValue::String(id) => Ok(id.clone()),
        _ => Err(()),
    })?;
    let borrowed: Vec<&str> = defended.iter().map(String::as_str).collect();
    let visibility = NarrativeFlow::assistant_content_visibility(&entries, &borrowed);
    let mut object = BTreeMap::new();
    object.insert(
        "hiddenMessageIds".to_string(),
        JsonValue::Array(
            visibility
                .hidden_message_ids
                .iter()
                .map(|id| JsonValue::String(id.clone()))
                .collect(),
        ),
    );
    object.insert(
        "hiddenAnswerSegmentIds".to_string(),
        JsonValue::Array(
            visibility
                .hidden_answer_segment_ids
                .iter()
                .map(|id| JsonValue::String(id.clone()))
                .collect(),
        ),
    );
    Ok(JsonValue::Object(object).to_json())
}

pub(crate) fn segments_json(
    anchor_seq: Option<i64>,
    next_anchor_seq: Option<i64>,
    all_json: &str,
) -> Result<String, ()> {
    let all = array_of(all_json, |value| {
        TurnNarrativeSegment::from_value(value).map_err(|_| ())
    })?;
    let matched = NarrativeFlow::segments(anchor_seq, next_anchor_seq, &all);
    Ok(JsonValue::Array(matched.iter().map(TurnNarrativeSegment::to_value).collect()).to_json())
}

pub(crate) fn claims_unanchored(
    segment_json: &str,
    turn_number: Option<i64>,
    turn_started_at_ms: Option<i64>,
) -> Result<bool, ()> {
    let root = parse_json(segment_json).map_err(|_| ())?;
    let segment = TurnNarrativeSegment::from_value(&root).map_err(|_| ())?;
    Ok(NarrativeFlow::claims_unanchored(
        &segment,
        turn_number,
        turn_started_at_ms,
    ))
}

pub(crate) fn is_truncated_prefix(narrative_text: &str, history_text: &str) -> bool {
    NarrativeFlow::is_truncated_prefix(narrative_text, history_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_state() -> String {
        r#"{"sessionId":"s1","revision":0,"segments":[],"answers":{}}"#.to_string()
    }

    #[test]
    fn decodes_and_reduces_an_update() {
        let data = r#"{
            "sessionId":"s1",
            "revision":3,
            "segment":{
                "segmentId":"seg-1",
                "phase":"running",
                "focus":"Reading files",
                "startedAt":1798025100803000001
            }
        }"#;
        let event = decode_event("narrative.update", data);
        assert!(!event.is_empty());
        let next = reduce(&empty_state(), &event).expect("reduces");
        let value = parse_json(&next).expect("json");
        let JsonValue::Object(object) = value else {
            panic!("state is an object");
        };
        assert_eq!(
            object.get("revision"),
            Some(&JsonValue::Integer(3)),
            "revision"
        );
        let JsonValue::Array(segments) = object.get("segments").expect("segments") else {
            panic!("segments array");
        };
        assert_eq!(segments.len(), 1);
    }

    #[test]
    fn ignores_unknown_events_and_bad_payloads() {
        assert!(decode_event("narrative.other", "{}").is_empty());
        assert!(decode_event("narrative.update", "not json").is_empty());
    }

    #[test]
    fn unions_with_null_semantics() {
        assert_eq!(union("null", "null").expect("union"), "null");
        let segment = r#"[{"segmentId":"seg-1","phase":"completed","focus":"","startedAt":1}]"#;
        let merged = union("null", segment).expect("union");
        assert!(merged.contains("seg-1"));
        assert_eq!(
            union(segment, "null").expect("union"),
            merged,
            "null is an empty side"
        );
    }

    #[test]
    fn liveness_uses_the_session_flag() {
        let state = r#"{
            "sessionId":"s1",
            "revision":1,
            "segments":[{
                "segmentId":"seg-1",
                "turn":1,
                "phase":"running",
                "focus":"",
                "startedAt":1
            }],
            "answers":{}
        }"#;
        assert!(is_session_live(state, None, Some(true)).expect("live"));
        assert!(is_session_live(state, None, Some(false)).expect("live"));
        let settled = NarrativeTurnRef {
            turn: Some(2),
            last_turn: None,
            ended_at_ms: Some(10),
            end_inferred: None,
            first_seq: Some(20),
            end_seq: Some(30),
            item_seqs: Vec::new(),
        };
        assert!(
            !is_session_live(state, Some(settled), Some(false)).expect("live"),
            "a settled turn supersedes an unanchored live row"
        );
    }

    #[test]
    fn marks_live_rows_interrupted() {
        let state = r#"{
            "sessionId":"s1",
            "revision":1,
            "segments":[{
                "segmentId":"seg-1",
                "phase":"running",
                "focus":"old",
                "startedAt":1
            }],
            "answers":{}
        }"#;
        let next = mark_link_interrupted(state, "Link lost").expect("interrupted");
        assert!(next.contains("\"phase\":\"interrupted\""));
        assert!(next.contains("Link lost"));
    }
}
