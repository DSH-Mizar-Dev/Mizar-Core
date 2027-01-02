//! JSON codecs for the narrative wire models.
//!
//! Integers are read only from `JsonValue::Integer`. A float is a decode error,
//! including a whole number written as `1.0`.

use std::collections::BTreeMap;

use mizar_protocol::{parse_json, JsonValue};

use crate::models::{
    DelegationProvenance, DelegationTarget, NarrativeAction, NarrativeActionKind,
    NarrativeActionStatus, NarrativeAnswerEvent, NarrativeAnswerState, NarrativePhase,
    NarrativeState, NarrativeThinking, NarrativeUpdateEvent, SessionNarrativeSnapshot,
    TurnNarrativeSegment,
};

/// Why a narrative payload was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError {
    pub path: String,
    pub message: &'static str,
}

impl DecodeError {
    fn new(path: impl Into<String>, message: &'static str) -> Self {
        Self {
            path: path.into(),
            message,
        }
    }
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for DecodeError {}

fn parse_root(text: &str) -> Result<JsonValue, DecodeError> {
    parse_json(text).map_err(|_| DecodeError::new("<root>", "invalid JSON"))
}

fn object<'a>(
    value: &'a JsonValue,
    path: &str,
) -> Result<&'a BTreeMap<String, JsonValue>, DecodeError> {
    match value {
        JsonValue::Object(map) => Ok(map),
        _ => Err(DecodeError::new(path, "expected object")),
    }
}

fn field_path(path: &str, key: &str) -> String {
    format!("{path}.{key}")
}

fn req_string(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
) -> Result<String, DecodeError> {
    match obj.get(key) {
        Some(JsonValue::String(value)) => Ok(value.clone()),
        _ => Err(DecodeError::new(field_path(path, key), "expected string")),
    }
}

fn opt_string(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
) -> Result<Option<String>, DecodeError> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(DecodeError::new(field_path(path, key), "expected string")),
    }
}

fn loose_string(obj: &BTreeMap<String, JsonValue>, key: &str) -> String {
    match obj.get(key) {
        Some(JsonValue::String(value)) => value.clone(),
        _ => String::new(),
    }
}

fn json_i64(value: &JsonValue) -> Option<i64> {
    match value {
        JsonValue::Integer(integer) => Some(*integer),
        _ => None,
    }
}

fn req_i64(obj: &BTreeMap<String, JsonValue>, key: &str, path: &str) -> Result<i64, DecodeError> {
    match obj.get(key).and_then(json_i64) {
        Some(value) => Ok(value),
        None => Err(DecodeError::new(field_path(path, key), "expected i64")),
    }
}

fn opt_i64(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
) -> Result<Option<i64>, DecodeError> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(value) => json_i64(value)
            .map(Some)
            .ok_or_else(|| DecodeError::new(field_path(path, key), "expected i64")),
    }
}

fn req_bool(obj: &BTreeMap<String, JsonValue>, key: &str, path: &str) -> Result<bool, DecodeError> {
    match obj.get(key) {
        Some(JsonValue::Bool(value)) => Ok(*value),
        _ => Err(DecodeError::new(field_path(path, key), "expected bool")),
    }
}

fn bool_or(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
    default: bool,
) -> Result<bool, DecodeError> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(default),
        Some(JsonValue::Bool(value)) => Ok(*value),
        Some(_) => Err(DecodeError::new(field_path(path, key), "expected bool")),
    }
}

fn opt_array<T>(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
    decode: impl FnMut(&JsonValue) -> Result<T, DecodeError>,
) -> Result<Vec<T>, DecodeError> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(Vec::new()),
        Some(JsonValue::Array(items)) => items.iter().map(decode).collect(),
        Some(_) => Err(DecodeError::new(field_path(path, key), "expected array")),
    }
}

fn req_array<T>(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
    decode: impl FnMut(&JsonValue) -> Result<T, DecodeError>,
) -> Result<Vec<T>, DecodeError> {
    match obj.get(key) {
        Some(JsonValue::Array(items)) => items.iter().map(decode).collect(),
        _ => Err(DecodeError::new(field_path(path, key), "expected array")),
    }
}

fn opt_with<T>(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    decode: impl FnOnce(&JsonValue) -> Result<T, DecodeError>,
) -> Result<Option<T>, DecodeError> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(value) => Ok(Some(decode(value)?)),
    }
}

fn req_with<T>(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
    decode: impl FnOnce(&JsonValue) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    match obj.get(key) {
        Some(value) if !matches!(value, JsonValue::Null) => decode(value),
        _ => Err(DecodeError::new(field_path(path, key), "missing field")),
    }
}

fn present_not_null<'a>(obj: &'a BTreeMap<String, JsonValue>, key: &str) -> Option<&'a JsonValue> {
    match obj.get(key) {
        Some(value) if !matches!(value, JsonValue::Null) => Some(value),
        _ => None,
    }
}

fn string_value(value: &str) -> JsonValue {
    JsonValue::String(value.to_string())
}

fn int_value(value: i64) -> JsonValue {
    JsonValue::Integer(value)
}

fn bool_value(value: bool) -> JsonValue {
    JsonValue::Bool(value)
}

fn opt_string_value(value: &Option<String>) -> JsonValue {
    match value {
        Some(text) => string_value(text),
        None => JsonValue::Null,
    }
}

fn opt_int_value(value: Option<i64>) -> JsonValue {
    match value {
        Some(integer) => int_value(integer),
        None => JsonValue::Null,
    }
}

fn object_from(fields: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn push_opt(fields: &mut Vec<(&str, JsonValue)>, key: &'static str, value: Option<JsonValue>) {
    if let Some(value) = value {
        fields.push((key, value));
    }
}

impl NarrativeThinking {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "thinking")?;
        Ok(Self {
            active: req_bool(obj, "active", "thinking")?,
            started_at: opt_i64(obj, "startedAt", "thinking")?,
            elapsed_ms: opt_i64(obj, "elapsedMs", "thinking")?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        object_from(vec![
            ("active", bool_value(self.active)),
            ("startedAt", opt_int_value(self.started_at)),
            ("elapsedMs", opt_int_value(self.elapsed_ms)),
        ])
    }
}

impl DelegationTarget {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "delegation")?;
        Ok(Self {
            delegation_id: req_string(obj, "delegationId", "delegation")?,
            route: req_string(obj, "route", "delegation")?,
            target_host_id: opt_string(obj, "targetHostId", "delegation")?,
            target_host_name: req_string(obj, "targetHostName", "delegation")?,
            target_engine: req_string(obj, "targetEngine", "delegation")?,
            target_session_id: req_string(obj, "targetSessionId", "delegation")?,
            archived: bool_or(obj, "archived", "delegation", false)?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        object_from(vec![
            ("delegationId", string_value(&self.delegation_id)),
            ("route", string_value(&self.route)),
            ("targetHostId", opt_string_value(&self.target_host_id)),
            ("targetHostName", string_value(&self.target_host_name)),
            ("targetEngine", string_value(&self.target_engine)),
            ("targetSessionId", string_value(&self.target_session_id)),
            ("archived", bool_value(self.archived)),
        ])
    }
}

impl DelegationProvenance {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "provenance")?;
        Ok(Self {
            delegation_id: req_string(obj, "delegationId", "provenance")?,
            route: req_string(obj, "route", "provenance")?,
            caller_host_id: req_string(obj, "callerHostId", "provenance")?,
            caller_host_name: req_string(obj, "callerHostName", "provenance")?,
            caller_engine: req_string(obj, "callerEngine", "provenance")?,
            caller_session_id: req_string(obj, "callerSessionId", "provenance")?,
            caller_title: opt_string(obj, "callerTitle", "provenance")?,
            prompt_preview: opt_string(obj, "promptPreview", "provenance")?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        object_from(vec![
            ("delegationId", string_value(&self.delegation_id)),
            ("route", string_value(&self.route)),
            ("callerHostId", string_value(&self.caller_host_id)),
            ("callerHostName", string_value(&self.caller_host_name)),
            ("callerEngine", string_value(&self.caller_engine)),
            ("callerSessionId", string_value(&self.caller_session_id)),
            ("callerTitle", opt_string_value(&self.caller_title)),
            ("promptPreview", opt_string_value(&self.prompt_preview)),
        ])
    }
}

impl NarrativeAction {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "action")?;
        Ok(Self {
            id: req_string(obj, "id", "action")?,
            kind: NarrativeActionKind::from_wire(&loose_string(obj, "kind")),
            kind_label: None,
            status: NarrativeActionStatus::from_wire(&loose_string(obj, "status")),
            status_label: None,
            present_text: opt_string(obj, "presentText", "action")?.unwrap_or_default(),
            past_text: opt_string(obj, "pastText", "action")?.unwrap_or_default(),
            target: opt_string(obj, "target", "action")?,
            file_path: opt_string(obj, "filePath", "action")?,
            file_ext: opt_string(obj, "fileExt", "action")?,
            line_range: opt_string(obj, "lineRange", "action")?,
            added_lines: opt_i64(obj, "addedLines", "action")?,
            deleted_lines: opt_i64(obj, "deletedLines", "action")?,
            started_at: opt_i64(obj, "startedAt", "action")?,
            ended_at: opt_i64(obj, "endedAt", "action")?,
            long_running: bool_or(obj, "longRunning", "action", false)?,
            delegation: opt_with(obj, "delegation", DelegationTarget::from_value)?,
            children: opt_array(obj, "children", "action", Self::from_value)?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        let mut fields = vec![
            ("id", string_value(&self.id)),
            ("kind", string_value(self.wire_kind())),
            ("status", string_value(self.wire_status())),
            ("presentText", string_value(&self.present_text)),
            ("pastText", string_value(&self.past_text)),
        ];
        push_opt(
            &mut fields,
            "target",
            self.target.as_deref().map(string_value),
        );
        push_opt(
            &mut fields,
            "filePath",
            self.file_path.as_deref().map(string_value),
        );
        push_opt(
            &mut fields,
            "fileExt",
            self.file_ext.as_deref().map(string_value),
        );
        push_opt(
            &mut fields,
            "lineRange",
            self.line_range.as_deref().map(string_value),
        );
        push_opt(&mut fields, "addedLines", self.added_lines.map(int_value));
        push_opt(
            &mut fields,
            "deletedLines",
            self.deleted_lines.map(int_value),
        );
        push_opt(&mut fields, "startedAt", self.started_at.map(int_value));
        push_opt(&mut fields, "endedAt", self.ended_at.map(int_value));
        fields.push(("longRunning", bool_value(self.long_running)));
        push_opt(
            &mut fields,
            "delegation",
            self.delegation.as_ref().map(DelegationTarget::to_value),
        );
        fields.push((
            "children",
            JsonValue::Array(self.children.iter().map(Self::to_value).collect()),
        ));
        object_from(fields)
    }
}

impl TurnNarrativeSegment {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "segment")?;
        let phase = NarrativePhase::from_wire(&req_string(obj, "phase", "segment")?);
        Ok(Self {
            segment_id: req_string(obj, "segmentId", "segment")?,
            turn: opt_i64(obj, "turn", "segment")?,
            anchor_seq: opt_i64(obj, "anchorSeq", "segment")?,
            phase,
            phase_label: None,
            focus: opt_string(obj, "focus", "segment")?.unwrap_or_default(),
            summary: opt_string(obj, "summary", "segment")?,
            started_at: opt_i64(obj, "startedAt", "segment")?.unwrap_or(0),
            ended_at: opt_i64(obj, "endedAt", "segment")?,
            thinking: opt_with(obj, "thinking", NarrativeThinking::from_value)?,
            items: opt_array(obj, "items", "segment", NarrativeAction::from_value)?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        object_from(vec![
            ("segmentId", string_value(&self.segment_id)),
            ("turn", opt_int_value(self.turn)),
            ("anchorSeq", opt_int_value(self.anchor_seq)),
            ("phase", string_value(self.wire_phase())),
            ("focus", string_value(&self.focus)),
            ("summary", opt_string_value(&self.summary)),
            ("startedAt", int_value(self.started_at)),
            ("endedAt", opt_int_value(self.ended_at)),
            (
                "thinking",
                self.thinking
                    .as_ref()
                    .map(NarrativeThinking::to_value)
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "items",
                JsonValue::Array(self.items.iter().map(NarrativeAction::to_value).collect()),
            ),
        ])
    }
}

impl NarrativeAnswerEvent {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "answer")?;
        let session_id = opt_string(obj, "sessionId", "answer")?.unwrap_or_default();
        let segment_id = req_string(obj, "segmentId", "answer")?;
        let turn = opt_i64(obj, "turn", "answer")?;
        let final_flag = bool_or(obj, "final", "answer", false)?;
        // Missing or null `delta` falls through to desktop's `text` field.
        // A non-empty string `full` is a legacy host that put the whole answer there.
        let (mut delta, used_desktop_text) = if let Some(value) = present_not_null(obj, "delta") {
            let text = value
                .as_str()
                .ok_or_else(|| DecodeError::new("answer.delta", "expected string"))?;
            (text.to_string(), false)
        } else if let Some(text) = opt_string(obj, "text", "answer")? {
            (text, true)
        } else {
            (String::new(), false)
        };
        let mut full = false;
        let mut saw_full_flag = false;
        if let Some(value) = present_not_null(obj, "full") {
            saw_full_flag = true;
            if let Some(flag) = value.as_bool() {
                full = flag;
            } else if let Some(replacement) = value.as_str() {
                if !replacement.is_empty() {
                    full = true;
                    delta = replacement.to_string();
                }
            }
        }
        if used_desktop_text && !saw_full_flag {
            full = true;
        }
        Ok(Self {
            session_id,
            segment_id,
            turn,
            delta,
            full,
            r#final: final_flag,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        let mut fields = vec![
            ("sessionId", string_value(&self.session_id)),
            ("segmentId", string_value(&self.segment_id)),
        ];
        push_opt(&mut fields, "turn", self.turn.map(int_value));
        fields.push(("delta", string_value(&self.delta)));
        fields.push(("full", bool_value(self.full)));
        fields.push(("final", bool_value(self.r#final)));
        object_from(fields)
    }
}

impl NarrativeUpdateEvent {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "update")?;
        Ok(Self {
            session_id: req_string(obj, "sessionId", "update")?,
            revision: req_i64(obj, "revision", "update")?,
            segment: req_with(obj, "segment", "update", TurnNarrativeSegment::from_value)?,
            provenance: opt_with(obj, "provenance", DelegationProvenance::from_value)?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        object_from(vec![
            ("sessionId", string_value(&self.session_id)),
            ("revision", int_value(self.revision)),
            ("segment", self.segment.to_value()),
            (
                "provenance",
                self.provenance
                    .as_ref()
                    .map(DelegationProvenance::to_value)
                    .unwrap_or(JsonValue::Null),
            ),
        ])
    }
}

impl SessionNarrativeSnapshot {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "snapshot")?;
        let session_id = req_string(obj, "sessionId", "snapshot")?;
        let mut active_answer = opt_with(obj, "activeAnswer", NarrativeAnswerEvent::from_value)?;
        if let Some(answer) = active_answer.as_mut() {
            if answer.session_id.is_empty() {
                answer.session_id = session_id.clone();
            }
        }
        Ok(Self {
            session_id,
            revision: opt_i64(obj, "revision", "snapshot")?.unwrap_or(0),
            segments: opt_array(
                obj,
                "segments",
                "snapshot",
                TurnNarrativeSegment::from_value,
            )?,
            active_answer,
            provenance: opt_with(obj, "provenance", DelegationProvenance::from_value)?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        object_from(vec![
            ("sessionId", string_value(&self.session_id)),
            ("revision", int_value(self.revision)),
            (
                "segments",
                JsonValue::Array(
                    self.segments
                        .iter()
                        .map(TurnNarrativeSegment::to_value)
                        .collect(),
                ),
            ),
            (
                "activeAnswer",
                self.active_answer
                    .as_ref()
                    .map(NarrativeAnswerEvent::to_value)
                    .unwrap_or(JsonValue::Null),
            ),
            (
                "provenance",
                self.provenance
                    .as_ref()
                    .map(DelegationProvenance::to_value)
                    .unwrap_or(JsonValue::Null),
            ),
        ])
    }
}

impl NarrativeAnswerState {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "answerState")?;
        Ok(Self {
            segment_id: req_string(obj, "segmentId", "answerState")?,
            turn: opt_i64(obj, "turn", "answerState")?,
            text: req_string(obj, "text", "answerState")?,
            r#final: req_bool(obj, "final", "answerState")?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        object_from(vec![
            ("segmentId", string_value(&self.segment_id)),
            ("turn", opt_int_value(self.turn)),
            ("text", string_value(&self.text)),
            ("final", bool_value(self.r#final)),
        ])
    }
}

impl NarrativeState {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "state")?;
        Ok(Self {
            session_id: req_string(obj, "sessionId", "state")?,
            revision: req_i64(obj, "revision", "state")?,
            segments: req_array(obj, "segments", "state", TurnNarrativeSegment::from_value)?,
            answers: answer_map(obj, "answers", "state")?,
            provenance: opt_with(obj, "provenance", DelegationProvenance::from_value)?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        let answers = JsonValue::Object(
            self.answers
                .iter()
                .map(|(id, answer)| (id.clone(), answer.to_value()))
                .collect(),
        );
        object_from(vec![
            ("sessionId", string_value(&self.session_id)),
            ("revision", int_value(self.revision)),
            (
                "segments",
                JsonValue::Array(
                    self.segments
                        .iter()
                        .map(TurnNarrativeSegment::to_value)
                        .collect(),
                ),
            ),
            ("answers", answers),
            (
                "provenance",
                self.provenance
                    .as_ref()
                    .map(DelegationProvenance::to_value)
                    .unwrap_or(JsonValue::Null),
            ),
        ])
    }
}

fn answer_map(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
) -> Result<BTreeMap<String, NarrativeAnswerState>, DecodeError> {
    match obj.get(key) {
        Some(JsonValue::Object(map)) => map
            .iter()
            .map(|(id, value)| Ok((id.clone(), NarrativeAnswerState::from_value(value)?)))
            .collect(),
        _ => Err(DecodeError::new(field_path(path, key), "expected object")),
    }
}
