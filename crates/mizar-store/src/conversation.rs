//! `MizarConversations/<session>.json`, one `CachedConversation`.
//!
//! `seq`, `anchorSeq`, and the other log positions are `i64`. A value above
//! `2^53` is not repaired in place: `needs_seq_precision_repair` is the 1.0.4
//! signal that the watermark must be re-read. Nil optionals are omitted, matching
//! synthesized `Codable`.

use std::path::Path;

use mizar_protocol::JsonValue;

use crate::date::SwiftDate;
use crate::error::StoreError;
use crate::io::{atomic_write, read_optional};
use crate::jsonext::{
    decode_array, expect_object, json_bool, json_i64, json_str, opt_array, opt_bool, opt_date,
    opt_f64, opt_i64, opt_object, opt_str, parse_root, render, req_array, req_bool, req_date,
    req_i64, req_str, ObjectBuilder,
};
use crate::narrative::{
    decode_provenance, decode_segment, encode_provenance, encode_segment, DelegationProvenance,
    TurnNarrativeSegment,
};
use crate::paths::conversation_path;
use crate::stats::{decode_stats, encode_stats, SessionStatsFrame};

/// `CachedConversation.seqPrecisionLimit`, which is `2^53`.
pub const SEQ_PRECISION_LIMIT: i64 = 1_i64 << 53;

/// Application Support folder name used by `FileConversationCache`.
pub const CONVERSATION_DIRECTORY: &str = "MizarConversations";

/// Flat on-disk shape of `ConversationItem`.
///
/// `kind` is `user`, `assistant`, `system`, `failure`, or `notice`. Any other
/// kind is kept and still decodes as a message, which is what the 1.0.4
/// `default` branch does, without renaming it on the way back out.
#[derive(Debug, Clone, PartialEq)]
pub enum ConversationItem {
    Message {
        id: String,
        role: MessageRole,
        text: String,
        at: SwiftDate,
    },
    Failure {
        id: String,
        message: String,
        at: SwiftDate,
    },
    Notice {
        id: String,
        text: String,
        at: SwiftDate,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum MessageRole {
    User,
    Assistant,
    System,
    /// A kind string 1.0.4 would read as a user message. Preserved verbatim.
    Other(String),
}

/// One turn, in the cache's property order. Nil fields are absent on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct ConversationTurn {
    pub turn: Option<i64>,
    pub last_turn: Option<i64>,
    pub prompts: Vec<ConversationItem>,
    pub steps: Vec<ConversationItem>,
    pub step_count: Option<i64>,
    pub started_at: Option<SwiftDate>,
    pub ended_at: Option<SwiftDate>,
    pub ended_reason: Option<String>,
    pub end_inferred: Option<bool>,
    pub first_seq: Option<i64>,
    pub end_seq: Option<i64>,
    pub token_usage: Option<TurnTokenUsage>,
    pub branch_unavailable: Option<bool>,
    pub deliverables: Option<Vec<DeliveredFile>>,
}

/// JSON key `totalTokens`. Negative counts fail, as in Swift.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnTokenUsage {
    pub total_tokens: i64,
}

/// JSON keys `path` and `description` (`detail` in Swift).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredFile {
    pub path: String,
    pub detail: Option<String>,
}

/// One session file.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedConversation {
    pub session_id: String,
    pub items: Vec<ConversationItem>,
    pub through_seq: Option<i64>,
    pub synced_at: SwiftDate,
    pub has_more: bool,
    pub turns: Option<Vec<ConversationTurn>>,
    pub oldest_seq: Option<i64>,
    pub history_cursor: Option<i64>,
    pub stats: Option<SessionStatsFrame>,
    pub delivered_seq: Option<i64>,
    pub synced_updated_at: Option<f64>,
    pub content_revision: Option<String>,
    pub narratives: Option<Vec<TurnNarrativeSegment>>,
    pub provenance: Option<DelegationProvenance>,
    pub seq_precision_fixed: Option<bool>,
}

impl CachedConversation {
    /// `deliveredSeq > 2^53` and the writer did not mark the integer as exact.
    pub fn needs_seq_precision_repair(&self) -> bool {
        match self.delivered_seq {
            Some(seq) if seq > SEQ_PRECISION_LIMIT => self.seq_precision_fixed != Some(true),
            _ => false,
        }
    }

    pub fn to_json(&self) -> Result<String, StoreError> {
        render(encode_conversation(self))
    }

    pub fn from_json(text: &str) -> Result<Self, StoreError> {
        decode_conversation(&parse_root(text)?)
    }
}

/// `{directory}/{sanitized session id}.json`.
pub fn conversation_file_path(directory: &Path, session_id: &str) -> std::path::PathBuf {
    conversation_path(directory, session_id)
}

/// Read one session. A missing file is `Ok(None)`. Corrupt JSON is an error.
pub fn load_conversation(
    directory: &Path,
    session_id: &str,
) -> Result<Option<CachedConversation>, StoreError> {
    let path = conversation_path(directory, session_id);
    match read_optional(&path)? {
        None => Ok(None),
        Some(text) => Ok(Some(CachedConversation::from_json(&text)?)),
    }
}

/// Replace one session file. The name comes from `conversation.session_id`.
pub fn store_conversation(
    directory: &Path,
    conversation: &CachedConversation,
) -> Result<(), StoreError> {
    let path = conversation_path(directory, &conversation.session_id);
    let json = conversation.to_json()?;
    atomic_write(&path, json.as_bytes())
}

fn decode_conversation(value: &JsonValue) -> Result<CachedConversation, StoreError> {
    let map = expect_object(value, "conversation")?;
    Ok(CachedConversation {
        session_id: req_str(map, "sessionId")?,
        items: decode_array(req_array(map, "items")?, decode_item)?,
        through_seq: opt_i64(map, "throughSeq")?,
        synced_at: req_date(map, "syncedAt")?,
        has_more: req_bool(map, "hasMore")?,
        turns: match opt_array(map, "turns")? {
            Some(items) => Some(decode_array(items, decode_turn)?),
            None => None,
        },
        oldest_seq: opt_i64(map, "oldestSeq")?,
        history_cursor: opt_i64(map, "historyCursor")?,
        stats: match opt_object(map, "stats")? {
            Some(object) => Some(decode_stats(&JsonValue::Object(object.clone()))?),
            None => None,
        },
        delivered_seq: opt_i64(map, "deliveredSeq")?,
        synced_updated_at: opt_f64(map, "syncedUpdatedAt")?,
        content_revision: opt_str(map, "contentRevision")?,
        narratives: match opt_array(map, "narratives")? {
            Some(items) => Some(decode_array(items, decode_segment)?),
            None => None,
        },
        provenance: match opt_object(map, "provenance")? {
            Some(object) => Some(decode_provenance(&JsonValue::Object(object.clone()))?),
            None => None,
        },
        seq_precision_fixed: opt_bool(map, "seqPrecisionFixed")?,
    })
}

fn encode_conversation(conversation: &CachedConversation) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.field("sessionId", json_str(&conversation.session_id));
    object.field(
        "items",
        JsonValue::Array(encode_items(&conversation.items)?),
    );
    object.optional("throughSeq", conversation.through_seq.map(json_i64));
    object.field("syncedAt", conversation.synced_at.to_json("syncedAt")?);
    object.field("hasMore", json_bool(conversation.has_more));
    if let Some(turns) = &conversation.turns {
        object.field("turns", JsonValue::Array(encode_turns(turns)?));
    }
    object.optional("oldestSeq", conversation.oldest_seq.map(json_i64));
    object.optional("historyCursor", conversation.history_cursor.map(json_i64));
    if let Some(stats) = &conversation.stats {
        object.field("stats", encode_stats(stats)?);
    }
    object.optional("deliveredSeq", conversation.delivered_seq.map(json_i64));
    if let Some(updated) = conversation.synced_updated_at {
        object.field(
            "syncedUpdatedAt",
            crate::jsonext::number_value(updated, "syncedUpdatedAt")?,
        );
    }
    object.optional(
        "contentRevision",
        conversation.content_revision.as_deref().map(json_str),
    );
    if let Some(narratives) = &conversation.narratives {
        let mut encoded = Vec::with_capacity(narratives.len());
        for segment in narratives {
            encoded.push(encode_segment(segment)?);
        }
        object.field("narratives", JsonValue::Array(encoded));
    }
    if let Some(provenance) = &conversation.provenance {
        object.field("provenance", encode_provenance(provenance));
    }
    object.optional(
        "seqPrecisionFixed",
        conversation.seq_precision_fixed.map(json_bool),
    );
    Ok(object.finish())
}

pub(crate) fn decode_item(value: &JsonValue) -> Result<ConversationItem, StoreError> {
    let map = expect_object(value, "items")?;
    let id = req_str(map, "id")?;
    let at = req_date(map, "at")?;
    let kind = req_str(map, "kind")?;
    match kind.as_str() {
        "failure" => Ok(ConversationItem::Failure {
            id,
            message: req_str(map, "message")?,
            at,
        }),
        "notice" => Ok(ConversationItem::Notice {
            id,
            text: req_str(map, "text")?,
            at,
        }),
        other => {
            let role = match other {
                "user" => MessageRole::User,
                "assistant" => MessageRole::Assistant,
                "system" => MessageRole::System,
                _ => MessageRole::Other(other.to_string()),
            };
            Ok(ConversationItem::Message {
                id,
                role,
                text: req_str(map, "text")?,
                at,
            })
        }
    }
}

pub(crate) fn encode_items(items: &[ConversationItem]) -> Result<Vec<JsonValue>, StoreError> {
    items.iter().map(encode_item).collect()
}

pub(crate) fn encode_item(item: &ConversationItem) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    match item {
        ConversationItem::Message { id, role, text, at } => {
            object.field("id", json_str(id));
            object.field("text", json_str(text));
            object.field("at", at.to_json("at")?);
            object.field("kind", json_str(role_kind(role)));
        }
        ConversationItem::Failure { id, message, at } => {
            object.field("id", json_str(id));
            object.field("kind", json_str("failure"));
            object.field("message", json_str(message));
            object.field("at", at.to_json("at")?);
        }
        ConversationItem::Notice { id, text, at } => {
            object.field("id", json_str(id));
            object.field("kind", json_str("notice"));
            object.field("text", json_str(text));
            object.field("at", at.to_json("at")?);
        }
    }
    Ok(object.finish())
}

fn role_kind(role: &MessageRole) -> &str {
    match role {
        MessageRole::User => "user",
        MessageRole::Assistant => "assistant",
        MessageRole::System => "system",
        MessageRole::Other(kind) => kind.as_str(),
    }
}

pub(crate) fn decode_turn(value: &JsonValue) -> Result<ConversationTurn, StoreError> {
    let map = expect_object(value, "turns")?;
    Ok(ConversationTurn {
        turn: opt_i64(map, "turn")?,
        last_turn: opt_i64(map, "lastTurn")?,
        prompts: decode_array(req_array(map, "prompts")?, decode_item)?,
        steps: decode_array(req_array(map, "steps")?, decode_item)?,
        step_count: opt_i64(map, "stepCount")?,
        started_at: opt_date(map, "startedAt")?,
        ended_at: opt_date(map, "endedAt")?,
        ended_reason: opt_str(map, "endedReason")?,
        end_inferred: opt_bool(map, "endInferred")?,
        first_seq: opt_i64(map, "firstSeq")?,
        end_seq: opt_i64(map, "endSeq")?,
        token_usage: match opt_object(map, "tokenUsage")? {
            Some(object) => Some(decode_turn_usage(object)?),
            None => None,
        },
        branch_unavailable: opt_bool(map, "branchUnavailable")?,
        deliverables: match opt_array(map, "deliverables")? {
            Some(items) => Some(decode_array(items, decode_file)?),
            None => None,
        },
    })
}

fn decode_turn_usage(
    map: &std::collections::BTreeMap<String, JsonValue>,
) -> Result<TurnTokenUsage, StoreError> {
    let total_tokens = req_i64(map, "totalTokens")?;
    if total_tokens < 0 {
        return Err(StoreError::Invalid("totalTokens"));
    }
    Ok(TurnTokenUsage { total_tokens })
}

fn decode_file(value: &JsonValue) -> Result<DeliveredFile, StoreError> {
    let map = expect_object(value, "deliverables")?;
    Ok(DeliveredFile {
        path: req_str(map, "path")?,
        detail: opt_str(map, "description")?,
    })
}

pub(crate) fn encode_turns(turns: &[ConversationTurn]) -> Result<Vec<JsonValue>, StoreError> {
    turns.iter().map(encode_turn).collect()
}

pub(crate) fn encode_turn(turn: &ConversationTurn) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.optional("turn", turn.turn.map(json_i64));
    object.optional("lastTurn", turn.last_turn.map(json_i64));
    object.field("prompts", JsonValue::Array(encode_items(&turn.prompts)?));
    object.field("steps", JsonValue::Array(encode_items(&turn.steps)?));
    object.optional("stepCount", turn.step_count.map(json_i64));
    if let Some(started) = turn.started_at {
        object.field("startedAt", started.to_json("startedAt")?);
    }
    if let Some(ended) = turn.ended_at {
        object.field("endedAt", ended.to_json("endedAt")?);
    }
    object.optional("endedReason", turn.ended_reason.as_deref().map(json_str));
    object.optional("endInferred", turn.end_inferred.map(json_bool));
    object.optional("firstSeq", turn.first_seq.map(json_i64));
    object.optional("endSeq", turn.end_seq.map(json_i64));
    if let Some(usage) = &turn.token_usage {
        let mut nested = ObjectBuilder::new();
        nested.field("totalTokens", json_i64(usage.total_tokens));
        object.field("tokenUsage", nested.finish());
    }
    object.optional("branchUnavailable", turn.branch_unavailable.map(json_bool));
    if let Some(files) = &turn.deliverables {
        let mut encoded = Vec::with_capacity(files.len());
        for file in files {
            let mut nested = ObjectBuilder::new();
            nested.field("path", json_str(&file.path));
            nested.optional("description", file.detail.as_deref().map(json_str));
            encoded.push(nested.finish());
        }
        object.field("deliverables", JsonValue::Array(encoded));
    }
    Ok(object.finish())
}
