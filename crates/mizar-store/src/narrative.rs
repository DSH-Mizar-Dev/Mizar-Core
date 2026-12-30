//! Narrative rows and delegation lineage stored on a conversation.
//!
//! Unknown phase, kind, and status strings are kept. iOS 1.0.4 maps an unknown
//! phase to `running`, an unknown kind to `tool`, and an unknown status to
//! `done`; rewriting those would change the file. Missing keys still take the
//! Swift defaults, because the encoder always writes the non-optional fields.

use std::collections::BTreeMap;

use mizar_protocol::JsonValue;

use crate::error::StoreError;
use crate::jsonext::{
    bool_or, decode_array, expect_object, i64_or, json_bool, json_i64, json_str, opt_array,
    opt_i64, opt_object, opt_str, req_str, string_or, ObjectBuilder,
};

#[derive(Debug, Clone, PartialEq)]
pub struct DelegationTarget {
    pub delegation_id: String,
    pub route: String,
    pub target_host_id: Option<String>,
    pub target_host_name: String,
    pub target_engine: String,
    pub target_session_id: String,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DelegationProvenance {
    pub delegation_id: String,
    pub route: String,
    pub caller_host_id: String,
    pub caller_host_name: String,
    pub caller_engine: String,
    pub caller_session_id: String,
    pub caller_title: Option<String>,
    pub prompt_preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NarrativeThinking {
    pub active: bool,
    pub started_at: Option<i64>,
    pub elapsed_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NarrativeAction {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub present_text: String,
    pub past_text: String,
    pub target: Option<String>,
    pub file_path: Option<String>,
    pub file_ext: Option<String>,
    pub line_range: Option<String>,
    pub added_lines: Option<i64>,
    pub deleted_lines: Option<i64>,
    pub started_at: Option<i64>,
    pub ended_at: Option<i64>,
    pub long_running: bool,
    pub delegation: Option<DelegationTarget>,
    pub children: Vec<NarrativeAction>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnNarrativeSegment {
    pub segment_id: String,
    pub turn: Option<i64>,
    pub anchor_seq: Option<i64>,
    pub phase: String,
    pub focus: String,
    pub summary: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub thinking: Option<NarrativeThinking>,
    pub items: Vec<NarrativeAction>,
}

pub(crate) fn decode_segment(value: &JsonValue) -> Result<TurnNarrativeSegment, StoreError> {
    let map = expect_object(value, "narratives")?;
    Ok(TurnNarrativeSegment {
        segment_id: req_str(map, "segmentId")?,
        turn: opt_i64(map, "turn")?,
        anchor_seq: opt_i64(map, "anchorSeq")?,
        phase: req_str(map, "phase")?,
        focus: string_or(map, "focus", "")?,
        summary: opt_str(map, "summary")?,
        started_at: i64_or(map, "startedAt", 0)?,
        ended_at: opt_i64(map, "endedAt")?,
        thinking: match opt_object(map, "thinking")? {
            Some(object) => Some(decode_thinking(object)?),
            None => None,
        },
        items: match opt_array(map, "items")? {
            Some(items) => decode_array(items, decode_action)?,
            None => Vec::new(),
        },
    })
}

fn decode_thinking(map: &BTreeMap<String, JsonValue>) -> Result<NarrativeThinking, StoreError> {
    Ok(NarrativeThinking {
        active: crate::jsonext::req_bool(map, "active")?,
        started_at: opt_i64(map, "startedAt")?,
        elapsed_ms: opt_i64(map, "elapsedMs")?,
    })
}

fn decode_action(value: &JsonValue) -> Result<NarrativeAction, StoreError> {
    let map = expect_object(value, "items")?;
    Ok(NarrativeAction {
        id: req_str(map, "id")?,
        kind: string_or(map, "kind", "tool")?,
        status: string_or(map, "status", "done")?,
        present_text: string_or(map, "presentText", "")?,
        past_text: string_or(map, "pastText", "")?,
        target: opt_str(map, "target")?,
        file_path: opt_str(map, "filePath")?,
        file_ext: opt_str(map, "fileExt")?,
        line_range: opt_str(map, "lineRange")?,
        added_lines: opt_i64(map, "addedLines")?,
        deleted_lines: opt_i64(map, "deletedLines")?,
        started_at: opt_i64(map, "startedAt")?,
        ended_at: opt_i64(map, "endedAt")?,
        long_running: bool_or(map, "longRunning", false)?,
        delegation: match opt_object(map, "delegation")? {
            Some(object) => Some(decode_target(object)?),
            None => None,
        },
        children: match opt_array(map, "children")? {
            Some(items) => decode_array(items, decode_action)?,
            None => Vec::new(),
        },
    })
}

fn decode_target(map: &BTreeMap<String, JsonValue>) -> Result<DelegationTarget, StoreError> {
    Ok(DelegationTarget {
        delegation_id: req_str(map, "delegationId")?,
        route: req_str(map, "route")?,
        target_host_id: opt_str(map, "targetHostId")?,
        target_host_name: req_str(map, "targetHostName")?,
        target_engine: req_str(map, "targetEngine")?,
        target_session_id: req_str(map, "targetSessionId")?,
        archived: bool_or(map, "archived", false)?,
    })
}

pub(crate) fn decode_provenance(value: &JsonValue) -> Result<DelegationProvenance, StoreError> {
    let map = expect_object(value, "provenance")?;
    Ok(DelegationProvenance {
        delegation_id: req_str(map, "delegationId")?,
        route: req_str(map, "route")?,
        caller_host_id: req_str(map, "callerHostId")?,
        caller_host_name: req_str(map, "callerHostName")?,
        caller_engine: req_str(map, "callerEngine")?,
        caller_session_id: req_str(map, "callerSessionId")?,
        caller_title: opt_str(map, "callerTitle")?,
        prompt_preview: opt_str(map, "promptPreview")?,
    })
}

pub(crate) fn encode_segment(segment: &TurnNarrativeSegment) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.field("segmentId", json_str(&segment.segment_id));
    object.optional("turn", segment.turn.map(json_i64));
    object.optional("anchorSeq", segment.anchor_seq.map(json_i64));
    object.field("phase", json_str(&segment.phase));
    object.field("focus", json_str(&segment.focus));
    object.optional("summary", segment.summary.as_deref().map(json_str));
    object.field("startedAt", json_i64(segment.started_at));
    object.optional("endedAt", segment.ended_at.map(json_i64));
    if let Some(thinking) = &segment.thinking {
        object.field("thinking", encode_thinking(thinking));
    }
    object.field("items", JsonValue::Array(encode_actions(&segment.items)?));
    Ok(object.finish())
}

fn encode_thinking(thinking: &NarrativeThinking) -> JsonValue {
    let mut object = ObjectBuilder::new();
    object.field("active", json_bool(thinking.active));
    object.optional("startedAt", thinking.started_at.map(json_i64));
    object.optional("elapsedMs", thinking.elapsed_ms.map(json_i64));
    object.finish()
}

fn encode_actions(actions: &[NarrativeAction]) -> Result<Vec<JsonValue>, StoreError> {
    actions.iter().map(encode_action).collect()
}

fn encode_action(action: &NarrativeAction) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.field("id", json_str(&action.id));
    object.field("kind", json_str(&action.kind));
    object.field("status", json_str(&action.status));
    object.field("presentText", json_str(&action.present_text));
    object.field("pastText", json_str(&action.past_text));
    object.optional("target", action.target.as_deref().map(json_str));
    object.optional("filePath", action.file_path.as_deref().map(json_str));
    object.optional("fileExt", action.file_ext.as_deref().map(json_str));
    object.optional("lineRange", action.line_range.as_deref().map(json_str));
    object.optional("addedLines", action.added_lines.map(json_i64));
    object.optional("deletedLines", action.deleted_lines.map(json_i64));
    object.optional("startedAt", action.started_at.map(json_i64));
    object.optional("endedAt", action.ended_at.map(json_i64));
    object.field("longRunning", json_bool(action.long_running));
    if let Some(delegation) = &action.delegation {
        object.field("delegation", encode_target(delegation));
    }
    object.field(
        "children",
        JsonValue::Array(encode_actions(&action.children)?),
    );
    Ok(object.finish())
}

fn encode_target(target: &DelegationTarget) -> JsonValue {
    let mut object = ObjectBuilder::new();
    object.field("delegationId", json_str(&target.delegation_id));
    object.field("route", json_str(&target.route));
    object.optional(
        "targetHostId",
        target.target_host_id.as_deref().map(json_str),
    );
    object.field("targetHostName", json_str(&target.target_host_name));
    object.field("targetEngine", json_str(&target.target_engine));
    object.field("targetSessionId", json_str(&target.target_session_id));
    object.field("archived", json_bool(target.archived));
    object.finish()
}

pub(crate) fn encode_provenance(provenance: &DelegationProvenance) -> JsonValue {
    let mut object = ObjectBuilder::new();
    object.field("delegationId", json_str(&provenance.delegation_id));
    object.field("route", json_str(&provenance.route));
    object.field("callerHostId", json_str(&provenance.caller_host_id));
    object.field("callerHostName", json_str(&provenance.caller_host_name));
    object.field("callerEngine", json_str(&provenance.caller_engine));
    object.field("callerSessionId", json_str(&provenance.caller_session_id));
    object.optional(
        "callerTitle",
        provenance.caller_title.as_deref().map(json_str),
    );
    object.optional(
        "promptPreview",
        provenance.prompt_preview.as_deref().map(json_str),
    );
    object.finish()
}
