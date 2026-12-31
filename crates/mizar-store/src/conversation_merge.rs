//! Pure conversation flattening, grouping, and merging rules from iOS 1.0.4.
//!
//! These are the JSON-in/JSON-out counterparts of `SessionMessagesResult.conversationItems()`,
//! `SessionMessagesResult.conversationTurns()`, `mergeConversations`, `mergeTurns`,
//! `mergingUnknownEcho`, and the turn settlement/repair helpers in
//! `ConversationCache.swift`. Dates are Swift reference seconds (2001-01-01 UTC),
//! matching the rest of `mizar-store`.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};

use mizar_protocol::JsonValue;

use crate::conversation::{
    decode_item, decode_turn, encode_items, encode_turn, encode_turns, ConversationItem,
    ConversationTurn, DeliveredFile, MessageRole, TurnTokenUsage,
};
use crate::date::SwiftDate;
use crate::error::StoreError;
use crate::jsonext::{decode_array, expect_object, parse_root, req_array};

/// `Date(timeIntervalSince1970: 0)` in Swift's reference-date seconds.
const EPOCH_REFERENCE_SECONDS: f64 = -978_307_200.0;
/// `Date.distantPast.timeIntervalSinceReferenceDate` on 64-bit Foundation.
const DISTANT_PAST_REFERENCE_SECONDS: f64 = -63_114_076_800.0;
/// `Date.distantFuture.timeIntervalSinceReferenceDate` on 64-bit Foundation.
const DISTANT_FUTURE_REFERENCE_SECONDS: f64 = 63_113_904_000.0;

const EPOCH_DATE: SwiftDate = SwiftDate {
    reference_seconds: EPOCH_REFERENCE_SECONDS,
};
const DISTANT_PAST_DATE: SwiftDate = SwiftDate {
    reference_seconds: DISTANT_PAST_REFERENCE_SECONDS,
};

fn error_message(error: StoreError) -> String {
    error.to_string()
}

// ---------------------------------------------------------------------------
// ConversationItem helpers and ordering
// ---------------------------------------------------------------------------

fn item_id(item: &ConversationItem) -> &str {
    match item {
        ConversationItem::Message { id, .. }
        | ConversationItem::Failure { id, .. }
        | ConversationItem::Notice { id, .. } => id,
    }
}

fn item_at(item: &ConversationItem) -> SwiftDate {
    match item {
        ConversationItem::Message { at, .. }
        | ConversationItem::Failure { at, .. }
        | ConversationItem::Notice { at, .. } => *at,
    }
}

fn item_seq(item: &ConversationItem) -> Option<i64> {
    let id = item_id(item);
    let suffix = id.strip_prefix("seq-")?;
    suffix.parse::<i64>().ok()
}

impl ConversationItem {
    /// The log position encoded in the identifier, when it has the `seq-<n>` shape.
    pub fn seq(&self) -> Option<i64> {
        item_seq(self)
    }

    /// When this item happened.
    pub fn at(&self) -> SwiftDate {
        item_at(self)
    }

    /// A total order over items, oldest first (`ConversationItem.precedes`).
    pub fn precedes(&self, other: &Self) -> bool {
        if let (Some(left_seq), Some(right_seq)) = (self.seq(), other.seq()) {
            if left_seq != right_seq {
                return left_seq < right_seq;
            }
        }
        let left_at = self.at().reference_seconds;
        let right_at = other.at().reference_seconds;
        if left_at != right_at {
            return left_at < right_at;
        }
        self.seq().unwrap_or(i64::MAX) < other.seq().unwrap_or(i64::MAX)
    }
}

fn item_order(left: &ConversationItem, right: &ConversationItem) -> Ordering {
    if left.precedes(right) {
        Ordering::Less
    } else if right.precedes(left) {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

fn union_items(first: &[ConversationItem], second: &[ConversationItem]) -> Vec<ConversationItem> {
    let mut by_id: BTreeMap<String, ConversationItem> = BTreeMap::new();
    for item in first {
        by_id.insert(item_id(item).to_string(), item.clone());
    }
    // The second list wins on a collision: it is the copy just fetched.
    for item in second {
        by_id.insert(item_id(item).to_string(), item.clone());
    }
    let mut values: Vec<ConversationItem> = by_id.into_values().collect();
    values.sort_by(item_order);
    values
}

// ---------------------------------------------------------------------------
// ConversationTurn semantics
// ---------------------------------------------------------------------------

fn earliest(first: Option<i64>, second: Option<i64>) -> Option<i64> {
    match (first, second) {
        (Some(first), Some(second)) => Some(first.min(second)),
        (Some(first), None) => Some(first),
        (None, Some(second)) => Some(second),
        (None, None) => None,
    }
}

fn adding(first: Option<i64>, second: Option<i64>) -> Option<i64> {
    if first.is_none() && second.is_none() {
        return None;
    }
    Some(first.unwrap_or(0) + second.unwrap_or(0))
}

fn most(first: Option<i64>, second: Option<i64>) -> Option<i64> {
    match (first, second) {
        (Some(first), Some(second)) => Some(first.max(second)),
        (Some(first), None) => Some(first),
        (None, Some(second)) => Some(second),
        (None, None) => None,
    }
}

fn unfinished(reason: Option<&str>) -> Option<String> {
    match reason {
        Some(reason) if reason != "completed" => Some(reason.to_string()),
        _ => None,
    }
}

fn earliest_date(first: Option<SwiftDate>, second: Option<SwiftDate>) -> Option<SwiftDate> {
    match (first, second) {
        (Some(first), Some(second)) => {
            if first.reference_seconds <= second.reference_seconds {
                Some(first)
            } else {
                Some(second)
            }
        }
        (Some(first), None) => Some(first),
        (None, Some(second)) => Some(second),
        (None, None) => None,
    }
}

impl ConversationTurn {
    /// Stable identity within a conversation (`ConversationTurn.id`).
    pub fn id(&self) -> String {
        match self.turn {
            Some(number) => number.to_string(),
            None => match self.order_seq() {
                Some(seq) => format!("unopened-{seq}"),
                None => "unopened-head".to_string(),
            },
        }
    }

    /// Where this turn sits in the log: `firstSeq`, else its earliest item position.
    pub fn order_seq(&self) -> Option<i64> {
        if let Some(first) = self.first_seq {
            return Some(first);
        }
        self.prompts
            .iter()
            .chain(self.steps.iter())
            .filter_map(item_seq)
            .min()
    }

    /// A total order over turns, oldest first (`ConversationTurn.precedes`).
    pub fn precedes(&self, other: &Self) -> bool {
        let lhs = self.order_seq().unwrap_or(i64::MAX);
        let rhs = other.order_seq().unwrap_or(i64::MAX);
        if lhs != rhs {
            return lhs < rhs;
        }
        self.turn.unwrap_or(i64::MAX) < other.turn.unwrap_or(i64::MAX)
    }

    /// Prompts and steps together, prompts first.
    pub fn items(&self) -> Vec<ConversationItem> {
        let mut items = self.prompts.clone();
        items.extend(self.steps.iter().cloned());
        items
    }

    /// Declared deliverables, with "the host said nothing" folded into none.
    pub fn files(&self) -> Vec<DeliveredFile> {
        self.deliverables.clone().unwrap_or_default()
    }

    /// Recorded duration when both ends are known.
    pub fn duration(&self) -> Option<f64> {
        let started = self.started_at?;
        let ended = self.ended_at?;
        Some((ended.reference_seconds - started.reference_seconds).max(0.0))
    }

    /// Elapsed time, counting a running turn up to `now`.
    pub fn elapsed(&self, now: SwiftDate) -> Option<f64> {
        let began = self.began_at()?;
        let end = self.ended_at.unwrap_or(now);
        Some((end.reference_seconds - began.reference_seconds).max(0.0))
    }

    /// Everything in the turn, in log order.
    pub fn ordered_items(&self) -> Vec<ConversationItem> {
        let mut items = self.items();
        items.sort_by(item_order);
        items
    }

    /// When the turn began, falling back to its earliest item.
    pub fn began_at(&self) -> Option<SwiftDate> {
        if let Some(started) = self.started_at {
            return Some(started);
        }
        let mut best: Option<f64> = None;
        for item in self.prompts.iter().chain(self.steps.iter()) {
            let at = item_at(item).reference_seconds;
            match best {
                Some(current) => {
                    if at < current {
                        best = Some(at);
                    }
                }
                None => best = Some(at),
            }
        }
        best.map(|reference_seconds| SwiftDate { reference_seconds })
    }

    /// Whether this is a numbered turn with no recorded end.
    pub fn is_running(&self) -> bool {
        self.turn.is_some() && self.ended_at.is_none()
    }

    /// Whether the end was inferred rather than read from the log.
    pub fn is_end_inferred(&self) -> bool {
        self.end_inferred == Some(true)
    }

    /// Whether this group holds nothing but a turn's ending.
    pub fn is_end_only(&self) -> bool {
        if self.turn.is_none()
            || self.ended_at.is_none()
            || self.started_at.is_some()
            || !self.prompts.is_empty()
        {
            return false;
        }
        self.steps
            .iter()
            .all(|item| matches!(item, ConversationItem::Failure { .. }))
    }

    /// Whether the turn ended without finishing or carries a failure item.
    pub fn failed(&self) -> bool {
        if let Some(reason) = self.ended_reason.as_deref() {
            if reason != "completed" {
                return true;
            }
        }
        self.steps
            .iter()
            .any(|item| matches!(item, ConversationItem::Failure { .. }))
    }

    /// This turn, with prompts put in front of the ones it already has.
    pub fn prepending(&self, extra: &[ConversationItem]) -> Self {
        let mut prompts = Vec::with_capacity(extra.len() + self.prompts.len());
        prompts.extend_from_slice(extra);
        prompts.extend(self.prompts.iter().cloned());
        ConversationTurn {
            prompts,
            ..self.clone()
        }
    }

    /// This turn, ended at an instant the log did not write down.
    pub fn settling(&self, end: SwiftDate) -> Self {
        ConversationTurn {
            ended_at: Some(end),
            end_inferred: Some(true),
            ..self.clone()
        }
    }

    /// This turn and the continuation that carried on from it, as one turn.
    pub fn absorbing(&self, next: &Self) -> Self {
        let continuation = next.started_at.is_some() || next.ended_at.is_some();
        let unfinished = unfinished(self.ended_reason.as_deref())
            .or_else(|| unfinished(next.ended_reason.as_deref()));
        let next_step_count = Some(next.step_count.unwrap_or(next.steps.len() as i64));
        ConversationTurn {
            turn: self.turn,
            last_turn: most(self.last_turn, next.last_turn.or(next.turn)),
            prompts: self.prompts.clone(),
            steps: union_items(&self.steps, &next.steps),
            step_count: adding(self.step_count, next_step_count),
            started_at: self.started_at,
            ended_at: if continuation {
                next.ended_at
            } else {
                self.ended_at
            },
            ended_reason: unfinished.or_else(|| {
                if continuation {
                    next.ended_reason.clone()
                } else {
                    self.ended_reason.clone()
                }
            }),
            end_inferred: if continuation {
                next.end_inferred
            } else {
                self.end_inferred
            },
            first_seq: earliest(self.first_seq, next.first_seq),
            end_seq: if continuation {
                next.end_seq
            } else {
                self.end_seq
            },
            token_usage: if continuation {
                next.token_usage.clone()
            } else {
                self.token_usage.clone()
            },
            branch_unavailable: if continuation {
                next.branch_unavailable
            } else {
                self.branch_unavailable
            },
            deliverables: if continuation {
                next.deliverables.clone()
            } else {
                self.deliverables.clone()
            },
        }
    }

    /// This turn, with another copy of itself folded in.
    pub fn merging(&self, other: &Self) -> Self {
        let self_final = self.last_turn.or(self.turn).unwrap_or(-1);
        let other_final = other.last_turn.or(other.turn).unwrap_or(-1);
        let ended: &ConversationTurn = if self_final != other_final {
            if self_final > other_final {
                self
            } else {
                other
            }
        } else if self.ended_at.is_some() && !self.is_end_inferred() {
            self
        } else if other.ended_at.is_some() && !other.is_end_inferred() {
            other
        } else if self.ended_at.is_some() {
            self
        } else {
            other
        };
        let same_final_turn = self.last_turn.or(self.turn) == other.last_turn.or(other.turn);
        let reason = match &ended.ended_reason {
            Some(reason) => Some(reason.clone()),
            None => {
                if same_final_turn {
                    if self.ended_at.is_some() {
                        other.ended_reason.clone()
                    } else {
                        self.ended_reason.clone()
                    }
                } else {
                    None
                }
            }
        };
        let started_at = earliest_date(self.started_at, other.started_at);
        let token_usage = ended.token_usage.clone().or_else(|| {
            if self.end_seq == other.end_seq {
                self.token_usage
                    .clone()
                    .or_else(|| other.token_usage.clone())
            } else {
                None
            }
        });
        let branch_unavailable = ended.branch_unavailable.or_else(|| {
            if self.end_seq == other.end_seq {
                self.branch_unavailable.or(other.branch_unavailable)
            } else {
                None
            }
        });
        ConversationTurn {
            turn: self.turn.or(other.turn),
            last_turn: most(self.last_turn, other.last_turn),
            // `other` first, so this copy -- the one just fetched -- wins where
            // the two describe the same item.
            prompts: union_items(&other.prompts, &self.prompts),
            steps: union_items(&other.steps, &self.steps),
            step_count: most(self.step_count, other.step_count),
            started_at,
            ended_at: ended.ended_at,
            ended_reason: reason,
            end_inferred: ended.end_inferred,
            first_seq: earliest(self.first_seq, other.first_seq),
            end_seq: ended.end_seq,
            token_usage,
            branch_unavailable,
            deliverables: ended
                .deliverables
                .clone()
                .or_else(|| self.deliverables.clone())
                .or_else(|| other.deliverables.clone()),
        }
    }
}

fn turn_order(left: &ConversationTurn, right: &ConversationTurn) -> Ordering {
    if left.precedes(right) {
        Ordering::Less
    } else if right.precedes(left) {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

// ---------------------------------------------------------------------------
// SessionRecord flattening (`conversationItems()`)
// ---------------------------------------------------------------------------

fn record_payload(raw: &JsonValue) -> &JsonValue {
    match raw {
        JsonValue::Object(members) => members.get("event").unwrap_or(raw),
        _ => raw,
    }
}

fn record_type(raw: &JsonValue) -> &str {
    raw.get("type").and_then(JsonValue::as_str).unwrap_or("")
}

fn event_name(raw: &JsonValue) -> &str {
    match record_payload(raw).get("type").and_then(JsonValue::as_str) {
        Some(name) => name,
        None => record_type(raw),
    }
}

fn record_seq(raw: &JsonValue) -> Option<i64> {
    record_payload(raw).get("seq").and_then(JsonValue::as_i64)
}

fn record_id(raw: &JsonValue) -> String {
    match record_seq(raw) {
        Some(seq) => format!("seq-{seq}"),
        None => format!("unknown-{}", event_name(raw)),
    }
}

fn record_timestamp(payload: &JsonValue) -> Result<Option<SwiftDate>, StoreError> {
    match payload.get("time").and_then(JsonValue::as_f64) {
        Some(millis) => Ok(Some(SwiftDate::from_unix_seconds(millis / 1000.0)?)),
        None => Ok(None),
    }
}

fn array_value(value: Option<&JsonValue>) -> Option<&[JsonValue]> {
    match value {
        Some(JsonValue::Array(items)) => Some(items),
        _ => None,
    }
}

fn is_user_authored(payload: &JsonValue) -> bool {
    let direct = payload
        .get("data")
        .and_then(|data| data.get("source"))
        .and_then(|source| source.get("kind"))
        .and_then(JsonValue::as_str);
    let nested = payload
        .get("data")
        .and_then(|data| data.get("message"))
        .and_then(|message| message.get("source"))
        .and_then(|source| source.get("kind"))
        .and_then(JsonValue::as_str);
    direct.or(nested) == Some("user")
}

fn message_text(payload: &JsonValue) -> Option<String> {
    let parts = array_value(
        payload
            .get("data")
            .and_then(|data| data.get("message"))
            .and_then(|message| message.get("content")),
    )
    .or_else(|| array_value(payload.get("data").and_then(|data| data.get("content"))))?;
    let mut texts = Vec::new();
    for part in parts {
        if part.get("type").and_then(JsonValue::as_str) == Some("text") {
            if let Some(text) = part.get("text").and_then(JsonValue::as_str) {
                texts.push(text.to_string());
            }
        }
    }
    if texts.is_empty() {
        None
    } else {
        Some(texts.join("\n"))
    }
}

fn stop_reason_item(payload: &JsonValue, id: String, at: SwiftDate) -> Vec<ConversationItem> {
    let message = payload
        .get("data")
        .and_then(|data| data.get("stopReason"))
        .and_then(|reason| reason.get("message"))
        .and_then(JsonValue::as_str)
        .or_else(|| {
            payload
                .get("data")
                .and_then(|data| data.get("error"))
                .and_then(|error| error.get("message"))
                .and_then(JsonValue::as_str)
        })
        .or_else(|| {
            payload
                .get("data")
                .and_then(|data| data.get("message"))
                .and_then(|message| message.get("stopReason"))
                .and_then(|reason| reason.get("message"))
                .and_then(JsonValue::as_str)
        });
    match message {
        Some(message) => vec![ConversationItem::Failure {
            id,
            message: message.to_string(),
            at,
        }],
        None => Vec::new(),
    }
}

fn record_items(raw: &JsonValue) -> Result<Vec<ConversationItem>, StoreError> {
    let payload = record_payload(raw);
    let at = record_timestamp(payload)?.unwrap_or(EPOCH_DATE);
    let id = record_id(raw);
    let name = event_name(raw);
    match name {
        "user/message" => {
            if !is_user_authored(payload) {
                return Ok(Vec::new());
            }
            let Some(text) = message_text(payload) else {
                return Ok(Vec::new());
            };
            Ok(vec![ConversationItem::Message {
                id,
                role: MessageRole::User,
                text,
                at,
            }])
        }
        "notice" => {
            let text = payload
                .get("data")
                .and_then(|data| data.get("text"))
                .and_then(JsonValue::as_str)
                .map(str::to_string)
                .or_else(|| message_text(payload));
            let Some(text) = text else {
                return Ok(Vec::new());
            };
            if text.is_empty() {
                return Ok(Vec::new());
            }
            Ok(vec![ConversationItem::Notice { id, text, at }])
        }
        "system/message" => Ok(Vec::new()),
        "assistant/message" => {
            if let Some(text) = message_text(payload) {
                Ok(vec![ConversationItem::Message {
                    id,
                    role: MessageRole::Assistant,
                    text,
                    at,
                }])
            } else {
                Ok(stop_reason_item(payload, id, at))
            }
        }
        _ => Ok(Vec::new()),
    }
}

fn conversation_items(records: &[JsonValue]) -> Result<Vec<ConversationItem>, StoreError> {
    let mut out: Vec<ConversationItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for record in records {
        for item in record_items(record)? {
            if !seen.insert(item_id(&item).to_string()) {
                continue;
            }
            if let ConversationItem::Message { role, text, .. } = &item {
                if let Some(ConversationItem::Message {
                    role: prior_role,
                    text: prior_text,
                    ..
                }) = out.last()
                {
                    if role == prior_role && text == prior_text {
                        continue;
                    }
                }
            }
            out.push(item);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Conversation grouping (`conversationTurns()`)
// ---------------------------------------------------------------------------

fn trim_swift_whitespace(value: &str) -> &str {
    value.trim_matches(|ch: char| ch.is_whitespace())
}

fn trimmed_path(path: &str) -> String {
    let mut value = trim_swift_whitespace(path).to_string();
    while let Some(rest) = value.strip_prefix("./") {
        value = rest.to_string();
    }
    value
}

fn parse_deliverables(data: Option<&JsonValue>) -> Vec<DeliveredFile> {
    let Some(entries) = array_value(data.and_then(|data| data.get("mizarDeliverables"))) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries {
        let Some(path) = entry.get("path").and_then(JsonValue::as_str) else {
            continue;
        };
        let trimmed = trimmed_path(path);
        if trimmed.is_empty() {
            continue;
        }
        let detail = entry
            .get("description")
            .and_then(JsonValue::as_str)
            .map(trim_swift_whitespace)
            .filter(|detail| !detail.is_empty())
            .map(str::to_string);
        files.push(DeliveredFile {
            path: trimmed,
            detail,
        });
    }
    files
}

fn set_optional<K: Ord, V>(map: &mut BTreeMap<K, V>, key: K, value: Option<V>) {
    match value {
        Some(value) => {
            map.insert(key, value);
        }
        None => {
            map.remove(&key);
        }
    }
}

struct TurnBuilder {
    order: Vec<Option<i64>>,
    prompts: BTreeMap<Option<i64>, Vec<ConversationItem>>,
    steps: BTreeMap<Option<i64>, Vec<ConversationItem>>,
    step_counts: BTreeMap<Option<i64>, i64>,
    started: BTreeMap<Option<i64>, SwiftDate>,
    ended: BTreeMap<Option<i64>, SwiftDate>,
    reason: BTreeMap<Option<i64>, String>,
    end_seqs: BTreeMap<Option<i64>, i64>,
    usages: BTreeMap<Option<i64>, TurnTokenUsage>,
    branch_flags: BTreeMap<Option<i64>, bool>,
    first_seq: BTreeMap<Option<i64>, i64>,
    first_at: BTreeMap<Option<i64>, SwiftDate>,
    pending_prompts: Vec<ConversationItem>,
    pending_notices: Vec<ConversationItem>,
    open: Option<i64>,
    open_is_set: bool,
    deliverables: BTreeMap<Option<i64>, Vec<DeliveredFile>>,
    placed_ids: BTreeMap<Option<i64>, HashSet<String>>,
    placed_step_ids: BTreeMap<Option<i64>, HashSet<String>>,
}

impl TurnBuilder {
    fn new() -> Self {
        Self {
            order: Vec::new(),
            prompts: BTreeMap::new(),
            steps: BTreeMap::new(),
            step_counts: BTreeMap::new(),
            started: BTreeMap::new(),
            ended: BTreeMap::new(),
            reason: BTreeMap::new(),
            end_seqs: BTreeMap::new(),
            usages: BTreeMap::new(),
            branch_flags: BTreeMap::new(),
            first_seq: BTreeMap::new(),
            first_at: BTreeMap::new(),
            pending_prompts: Vec::new(),
            pending_notices: Vec::new(),
            open: None,
            open_is_set: false,
            deliverables: BTreeMap::new(),
            placed_ids: BTreeMap::new(),
            placed_step_ids: BTreeMap::new(),
        }
    }

    fn note(&mut self, turn: Option<i64>, seq: Option<i64>, at: Option<SwiftDate>) {
        if let Some(seq) = seq {
            let current = self.first_seq.get(&turn).copied().unwrap_or(i64::MAX);
            if seq < current {
                self.first_seq.insert(turn, seq);
            }
        }
        if let Some(at) = at {
            let current = self
                .first_at
                .get(&turn)
                .copied()
                .map(|date| date.reference_seconds)
                .unwrap_or(DISTANT_FUTURE_REFERENCE_SECONDS);
            if at.reference_seconds < current {
                self.first_at.insert(turn, at);
            }
        }
    }

    fn containing_turn(&self, seq: i64) -> Option<i64> {
        for candidate in self.order.iter().rev() {
            let Some(candidate) = candidate else {
                continue;
            };
            let Some(start) = self.first_seq.get(&Some(*candidate)).copied() else {
                continue;
            };
            if start > seq {
                continue;
            }
            if let Some(end) = self.end_seqs.get(&Some(*candidate)).copied() {
                if seq <= end {
                    return Some(*candidate);
                }
            } else if self.open == Some(*candidate) {
                return Some(*candidate);
            }
        }
        None
    }

    fn place(&mut self, items: Vec<ConversationItem>, turn: Option<i64>, step: bool) {
        let mut kept = Vec::new();
        if step {
            let placed = self.placed_step_ids.entry(turn).or_default();
            for item in items {
                if placed.insert(item_id(&item).to_string()) {
                    kept.push(item);
                }
            }
        } else {
            let placed = self.placed_ids.entry(turn).or_default();
            for item in items {
                if placed.insert(item_id(&item).to_string()) {
                    kept.push(item);
                }
            }
        }
        if kept.is_empty() {
            return;
        }
        if step {
            self.steps.entry(turn).or_default().extend(kept);
        } else {
            self.prompts.entry(turn).or_default().extend(kept);
        }
    }

    fn flush_pending(&mut self, turn: Option<i64>) {
        if !self.pending_prompts.is_empty() {
            let pending = std::mem::take(&mut self.pending_prompts);
            self.place(pending, turn, false);
        }
        if !self.pending_notices.is_empty() {
            let pending = std::mem::take(&mut self.pending_notices);
            self.place(pending, turn, true);
        }
    }

    fn on_turn_start(&mut self, turn: Option<i64>, seq: Option<i64>, at: Option<SwiftDate>) {
        if !self.order.contains(&turn) {
            self.order.push(turn);
        }
        set_optional(&mut self.started, turn, at);
        self.note(turn, seq, at);
        self.open = turn;
        self.open_is_set = true;
        self.flush_pending(turn);
    }

    fn on_step_start(&mut self, turn: Option<i64>, seq: Option<i64>, at: Option<SwiftDate>) {
        if !self.order.contains(&turn) {
            self.order.push(turn);
        }
        self.note(turn, seq, at);
        let count = self.step_counts.entry(turn).or_insert(0);
        *count += 1;
    }

    fn on_turn_end(
        &mut self,
        turn: Option<i64>,
        seq: Option<i64>,
        at: Option<SwiftDate>,
        data: Option<&JsonValue>,
        record_id: &str,
    ) {
        if let Some(number) = turn {
            if !self.order.contains(&Some(number)) {
                self.order.push(Some(number));
            }
        }
        set_optional(&mut self.ended, turn, at);
        set_optional(&mut self.end_seqs, turn, seq);
        if let Some(count) = data
            .and_then(|data| data.get("mizarTokenUsage"))
            .and_then(|usage| usage.get("totalTokens"))
            .and_then(JsonValue::as_i64)
        {
            if count < 0 {
                self.usages.remove(&turn);
            } else {
                self.usages.insert(
                    turn,
                    TurnTokenUsage {
                        total_tokens: count,
                    },
                );
            }
        }
        let branch = data
            .and_then(|data| data.get("mizarBranchUnavailable"))
            .and_then(JsonValue::as_bool);
        set_optional(&mut self.branch_flags, turn, branch);
        let declared = parse_deliverables(data);
        if declared.is_empty() {
            self.deliverables.remove(&turn);
        } else {
            self.deliverables.insert(turn, declared);
        }
        self.note(turn, seq, None);
        if self.open_is_set && self.open == turn {
            self.open_is_set = false;
        }
        let kind = data
            .and_then(|data| data.get("reason"))
            .and_then(|reason| reason.get("kind"))
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        set_optional(&mut self.reason, turn, kind.clone());
        if let Some(kind) = kind {
            if kind != "completed" {
                let empty = self.steps.get(&turn).is_none_or(Vec::is_empty);
                if empty {
                    let detail = data
                        .and_then(|data| data.get("reason"))
                        .and_then(|reason| reason.get("error"))
                        .and_then(|error| error.get("message"))
                        .and_then(JsonValue::as_str);
                    let message = detail.map(str::to_string).unwrap_or_else(|| kind.clone());
                    let failure_at = at.unwrap_or(DISTANT_PAST_DATE);
                    self.place(
                        vec![ConversationItem::Failure {
                            id: record_id.to_string(),
                            message,
                            at: failure_at,
                        }],
                        turn,
                        true,
                    );
                }
            }
        }
    }

    fn on_notice(&mut self, items: Vec<ConversationItem>, turn: Option<i64>, seq: Option<i64>) {
        if let Some(number) = turn {
            if self.order.contains(&Some(number)) {
                self.place(items, Some(number), true);
                return;
            }
        }
        if let Some(seq) = seq {
            if let Some(containing) = self.containing_turn(seq) {
                self.place(items, Some(containing), true);
                return;
            }
        }
        if self.open_is_set {
            self.place(items, self.open, true);
        } else {
            self.pending_notices.extend(items);
        }
    }

    fn on_user_message(
        &mut self,
        items: Vec<ConversationItem>,
        turn: Option<i64>,
        seq: Option<i64>,
    ) {
        if let Some(number) = turn {
            if self.order.contains(&Some(number)) {
                self.place(items, Some(number), false);
                return;
            }
        }
        if let Some(seq) = seq {
            if let Some(containing) = self.containing_turn(seq) {
                self.place(items, Some(containing), false);
                return;
            }
        }
        if self.open_is_set {
            self.place(items, self.open, false);
        } else {
            self.pending_prompts.extend(items);
        }
    }

    fn on_assistant_message(
        &mut self,
        items: Vec<ConversationItem>,
        turn: Option<i64>,
        seq: Option<i64>,
    ) {
        if !self.order.contains(&turn) {
            self.order.push(turn);
        }
        self.note(turn, seq, None);
        self.flush_pending(turn);
        self.place(items, turn, true);
    }

    fn finish(&mut self) -> Vec<ConversationTurn> {
        if !self.pending_prompts.is_empty() || !self.pending_notices.is_empty() {
            self.order.push(None);
            let pending_prompts = std::mem::take(&mut self.pending_prompts);
            let pending_notices = std::mem::take(&mut self.pending_notices);
            if !pending_prompts.is_empty() {
                self.place(pending_prompts, None, false);
            }
            if !pending_notices.is_empty() {
                self.place(pending_notices, None, true);
            }
        }
        let mut turns = Vec::with_capacity(self.order.len());
        for turn in &self.order {
            let key = *turn;
            let prompts = self.prompts.get(&key).cloned().unwrap_or_default();
            let steps = self.steps.get(&key).cloned().unwrap_or_default();
            let started_at = self
                .started
                .get(&key)
                .copied()
                .or_else(|| self.first_at.get(&key).copied());
            turns.push(ConversationTurn {
                turn: key,
                last_turn: key,
                prompts,
                steps,
                step_count: self.step_counts.get(&key).copied(),
                started_at,
                ended_at: self.ended.get(&key).copied(),
                ended_reason: self.reason.get(&key).cloned(),
                end_inferred: None,
                first_seq: self.first_seq.get(&key).copied(),
                end_seq: self.end_seqs.get(&key).copied(),
                token_usage: self.usages.get(&key).cloned(),
                branch_unavailable: self.branch_flags.get(&key).copied(),
                deliverables: self.deliverables.get(&key).cloned(),
            });
        }
        turns
    }
}

fn conversation_turns(records: &[JsonValue]) -> Result<Vec<ConversationTurn>, StoreError> {
    let mut builder = TurnBuilder::new();
    for record in records {
        let payload = record_payload(record);
        let name = event_name(record);
        let data = payload.get("data");
        let turn = data
            .and_then(|data| data.get("turn"))
            .and_then(JsonValue::as_i64);
        let seq = record_seq(record);
        let at = record_timestamp(payload)?;
        match name {
            "turn/start" => builder.on_turn_start(turn, seq, at),
            "step/start" => builder.on_step_start(turn, seq, at),
            "turn/end" => {
                let record_id = record_id(record);
                builder.on_turn_end(turn, seq, at, data, &record_id);
            }
            "notice" => {
                let items = record_items(record)?;
                if items.is_empty() {
                    continue;
                }
                builder.on_notice(items, turn, seq);
            }
            "user/message" => {
                let items = record_items(record)?;
                if items.is_empty() {
                    continue;
                }
                builder.on_user_message(items, turn, seq);
            }
            "assistant/message" => {
                let items = record_items(record)?;
                if items.is_empty() {
                    continue;
                }
                builder.on_assistant_message(items, turn, seq);
            }
            _ => continue,
        }
    }
    Ok(builder.finish())
}

// ---------------------------------------------------------------------------
// Merging and repair algorithms
// ---------------------------------------------------------------------------

fn merge_conversations(
    cached: Vec<ConversationItem>,
    fresh: Vec<ConversationItem>,
) -> Vec<ConversationItem> {
    let mut by_id: BTreeMap<String, ConversationItem> = BTreeMap::new();
    for item in cached {
        by_id.insert(item_id(&item).to_string(), item);
    }
    // Fresh wins on a collision: it is the host's current answer.
    for item in fresh {
        by_id.insert(item_id(&item).to_string(), item);
    }
    let mut values: Vec<ConversationItem> = by_id.into_values().collect();
    values.sort_by(item_order);
    values
}

fn merge_unknown_echo(
    cached: Vec<ConversationItem>,
    fresh: Vec<ConversationItem>,
) -> Vec<ConversationItem> {
    let mut by_id: BTreeMap<String, ConversationItem> = BTreeMap::new();
    for item in cached {
        by_id.insert(item_id(&item).to_string(), item);
    }
    for item in fresh {
        let id = item_id(&item).to_string();
        by_id.entry(id).or_insert(item);
    }
    let mut values: Vec<ConversationItem> = by_id.into_values().collect();
    values.sort_by(item_order);
    values
}

fn reclaim_stranded_prompts(turns: Vec<ConversationTurn>) -> Vec<ConversationTurn> {
    let carried: HashSet<String> = turns
        .iter()
        .filter(|turn| turn.turn.is_some())
        .flat_map(|turn| turn.prompts.iter().map(|item| item_id(item).to_string()))
        .collect();
    let groups: Vec<ConversationTurn> = turns
        .into_iter()
        .filter_map(|turn| {
            if turn.turn.is_none() && !turn.prompts.is_empty() {
                let unclaimed: Vec<ConversationItem> = turn
                    .prompts
                    .into_iter()
                    .filter(|item| !carried.contains(item_id(item)))
                    .collect();
                if unclaimed.is_empty() {
                    return None;
                }
                return Some(ConversationTurn {
                    turn: None,
                    last_turn: turn.last_turn,
                    prompts: unclaimed,
                    steps: turn.steps,
                    step_count: turn.step_count,
                    started_at: turn.started_at,
                    ended_at: turn.ended_at,
                    ended_reason: turn.ended_reason,
                    end_inferred: turn.end_inferred,
                    first_seq: turn.first_seq,
                    end_seq: None,
                    token_usage: None,
                    branch_unavailable: None,
                    deliverables: None,
                });
            }
            Some(turn)
        })
        .collect();

    let mut out: Vec<ConversationTurn> = Vec::new();
    let mut held: Option<ConversationTurn> = None;
    for turn in groups {
        if turn.turn.is_none() && !turn.prompts.is_empty() {
            let open_accepts = match out.last() {
                Some(open) => {
                    open.turn.is_some() && open.ended_at.is_none() && positioned(&turn, open)
                }
                None => false,
            };
            if open_accepts {
                let open = out.pop().expect("checked last above");
                let merged = open.prepending(&turn.prompts);
                out.push(merged);
                continue;
            }
            if let Some(previous) = held.take() {
                out.push(previous);
            }
            held = Some(turn);
            continue;
        }
        let Some(previous) = held.take() else {
            out.push(turn);
            continue;
        };
        let follows_it = match (previous.order_seq(), turn.order_seq()) {
            (Some(before), Some(after)) => before < after,
            _ => false,
        };
        if turn.prompts.is_empty() && follows_it {
            out.push(turn.prepending(&previous.prompts));
        } else {
            out.push(previous);
            out.push(turn);
        }
    }
    if let Some(held) = held {
        out.push(held);
    }
    out
}

fn positioned(group: &ConversationTurn, turn: &ConversationTurn) -> bool {
    match (group.order_seq(), turn.order_seq()) {
        (Some(group_seq), Some(turn_seq)) => turn_seq <= group_seq,
        _ => true,
    }
}

fn continuation_follows(previous: &ConversationTurn, next: &ConversationTurn) -> bool {
    match next.turn {
        Some(number) if number > 0 => {
            let Some(previous_number) = previous.last_turn.or(previous.turn) else {
                return false;
            };
            previous_number.checked_add(1) == Some(number)
        }
        _ => true,
    }
}

fn collapse_continuations(turns: Vec<ConversationTurn>) -> Vec<ConversationTurn> {
    let mut out: Vec<ConversationTurn> = Vec::new();
    for turn in turns {
        let absorbs = if turn.prompts.is_empty() {
            match out.last() {
                Some(previous) => {
                    !previous.prompts.is_empty() && continuation_follows(previous, &turn)
                }
                None => false,
            }
        } else {
            false
        };
        if absorbs {
            let previous = out.pop().expect("checked last above");
            out.push(previous.absorbing(&turn));
        } else {
            out.push(turn);
        }
    }
    out
}

fn repairing_overfolded_chains(turns: Vec<ConversationTurn>) -> Vec<ConversationTurn> {
    let numbers: Vec<i64> = turns.iter().filter_map(|turn| turn.turn).collect();
    if numbers.is_empty() {
        return turns;
    }
    let has_overfold = turns.iter().any(|turn| match (turn.turn, turn.last_turn) {
        (Some(first), Some(last)) if last > first => numbers
            .iter()
            .any(|&number| number > first && number <= last),
        _ => false,
    });
    if !has_overfold {
        return turns;
    }

    let mut out: Vec<ConversationTurn> = Vec::with_capacity(turns.len());
    for (index, turn) in turns.iter().enumerate() {
        let (Some(first), Some(last)) = (turn.turn, turn.last_turn) else {
            out.push(turn.clone());
            continue;
        };
        if last <= first {
            out.push(turn.clone());
            continue;
        }
        let absorbed: Vec<&ConversationTurn> = turns
            .iter()
            .skip(index + 1)
            .filter(|candidate| match candidate.turn {
                Some(number) => number > first && number <= last,
                None => false,
            })
            .collect();
        let next = absorbed
            .iter()
            .copied()
            .min_by_key(|candidate| candidate.order_seq().unwrap_or(i64::MAX));
        let Some(next) = next else {
            out.push(turn.clone());
            continue;
        };
        let boundary = next.order_seq();
        let borrowed_steps: HashSet<String> = absorbed
            .iter()
            .flat_map(|candidate| candidate.steps.iter().map(|item| item_id(item).to_string()))
            .collect();
        let borrowed_prompts: HashSet<String> = absorbed
            .iter()
            .flat_map(|candidate| {
                candidate
                    .prompts
                    .iter()
                    .map(|item| item_id(item).to_string())
            })
            .collect();
        let kept_steps: Vec<ConversationItem> = turn
            .steps
            .iter()
            .filter(|step| {
                if borrowed_steps.contains(item_id(step)) {
                    return false;
                }
                if let (Some(boundary), Some(seq)) = (boundary, step.seq()) {
                    return seq < boundary;
                }
                true
            })
            .cloned()
            .collect();
        let prompts: Vec<ConversationItem> = turn
            .prompts
            .iter()
            .filter(|prompt| !borrowed_prompts.contains(item_id(prompt)))
            .cloned()
            .collect();
        let ended_at = next
            .began_at()
            .or(turn.ended_at)
            .or(turn.started_at)
            .unwrap_or(EPOCH_DATE);
        out.push(ConversationTurn {
            turn: Some(first),
            last_turn: Some(first),
            prompts,
            steps: kept_steps,
            step_count: None,
            started_at: turn.started_at,
            ended_at: Some(ended_at),
            ended_reason: None,
            end_inferred: Some(true),
            first_seq: turn.first_seq,
            end_seq: None,
            token_usage: None,
            branch_unavailable: None,
            deliverables: None,
        });
    }
    out
}

fn merge_turns(
    cached: Vec<ConversationTurn>,
    fresh: Vec<ConversationTurn>,
    preserving_known_items: bool,
) -> Vec<ConversationTurn> {
    let mut by_id: BTreeMap<String, ConversationTurn> = BTreeMap::new();
    for turn in cached {
        by_id.insert(turn.id(), turn);
    }
    for turn in fresh {
        let id = turn.id();
        if let Some(known) = by_id.get(&id).cloned() {
            let merged = if preserving_known_items {
                known.merging(&turn)
            } else {
                turn.merging(&known)
            };
            by_id.insert(id, merged);
            continue;
        }
        if let Some(number) = turn.turn {
            let chain_key = by_id
                .iter()
                .find(|(_, value)| value.last_turn == Some(number))
                .map(|(key, _)| key.clone());
            if let Some(key) = chain_key {
                if let Some(known) = by_id.get(&key).cloned() {
                    let merged = known.merging(&turn);
                    by_id.insert(key, merged);
                    continue;
                }
            }
        }
        if !turn.is_end_only() {
            by_id.insert(id, turn);
        }
    }
    let mut values: Vec<ConversationTurn> = by_id.into_values().collect();
    values.sort_by(turn_order);
    let reclaimed = reclaim_stranded_prompts(values);
    let collapsed = collapse_continuations(reclaimed);
    repairing_overfolded_chains(collapsed)
}

struct StaleRunningTurn {
    turn: ConversationTurn,
    before_seq: Option<i64>,
}

fn next_turn<'a>(
    after: &ConversationTurn,
    turns: &'a [ConversationTurn],
) -> Option<&'a ConversationTurn> {
    let number = after.turn?;
    let mut best: Option<&ConversationTurn> = None;
    for candidate in turns {
        if candidate.turn.unwrap_or(i64::MIN) <= number {
            continue;
        }
        let candidate_key = candidate.turn.unwrap_or(i64::MAX);
        match best {
            None => best = Some(candidate),
            Some(current) => {
                if candidate_key < current.turn.unwrap_or(i64::MAX) {
                    best = Some(candidate);
                }
            }
        }
    }
    best
}

fn stale_running_turn(turns: &[ConversationTurn]) -> Option<StaleRunningTurn> {
    for turn in turns.iter().filter(|turn| turn.is_running()) {
        if next_turn(turn, turns).is_none() {
            continue;
        }
        let threshold = turn.turn.unwrap_or(i64::MAX);
        let before_seq = turns
            .iter()
            .filter(|candidate| candidate.turn.unwrap_or(i64::MIN) > threshold)
            .filter_map(|candidate| candidate.order_seq())
            .min();
        return Some(StaleRunningTurn {
            turn: turn.clone(),
            before_seq,
        });
    }
    None
}

fn max_item_at(turn: &ConversationTurn) -> Option<SwiftDate> {
    let mut best: Option<f64> = None;
    for item in turn.prompts.iter().chain(turn.steps.iter()) {
        let at = item_at(item).reference_seconds;
        match best {
            Some(current) => {
                if at > current {
                    best = Some(at);
                }
            }
            None => best = Some(at),
        }
    }
    best.map(|reference_seconds| SwiftDate { reference_seconds })
}

fn settling_stale_runs(turns: Vec<ConversationTurn>) -> Vec<ConversationTurn> {
    let mut out = turns.clone();
    let mut settled = false;
    for index in 0..turns.len() {
        if !turns[index].is_running() {
            continue;
        }
        let Some(next) = next_turn(&turns[index], &turns) else {
            continue;
        };
        let end = next
            .began_at()
            .or_else(|| max_item_at(&turns[index]))
            .or_else(|| turns[index].began_at())
            .unwrap_or(EPOCH_DATE);
        out[index] = turns[index].settling(end);
        settled = true;
    }
    if settled {
        out
    } else {
        turns
    }
}

fn settling_confirmed_runs(turns: Vec<ConversationTurn>, end: SwiftDate) -> Vec<ConversationTurn> {
    let mut out = turns.clone();
    let mut changed = false;
    for turn in &mut out {
        if turn.is_running() {
            let settled = turn.settling(end);
            *turn = settled;
            changed = true;
        }
    }
    if changed {
        out
    } else {
        turns
    }
}

// ---------------------------------------------------------------------------
// JSON APIs
// ---------------------------------------------------------------------------

fn decode_items_json(text: &str) -> Result<Vec<ConversationItem>, String> {
    let root = parse_root(text).map_err(error_message)?;
    match root {
        JsonValue::Array(items) => decode_array(&items, decode_item).map_err(error_message),
        _ => Err("expected a JSON array of ConversationItem".to_string()),
    }
}

fn encode_items_json(items: &[ConversationItem]) -> Result<String, String> {
    let encoded = encode_items(items).map_err(error_message)?;
    Ok(JsonValue::Array(encoded).to_json())
}

fn decode_turns_json(text: &str) -> Result<Vec<ConversationTurn>, String> {
    let root = parse_root(text).map_err(error_message)?;
    match root {
        JsonValue::Array(turns) => decode_array(&turns, decode_turn).map_err(error_message),
        _ => Err("expected a JSON array of ConversationTurn".to_string()),
    }
}

fn encode_turns_json(turns: &[ConversationTurn]) -> Result<String, String> {
    let encoded = encode_turns(turns).map_err(error_message)?;
    Ok(JsonValue::Array(encoded).to_json())
}

/// Flatten raw `SessionRecord` JSON values into `ConversationItem` JSON.
///
/// The input is a JSON array of records, as in `SessionMessagesResult.records`.
/// Each record may be bare (`{"type","seq","time","data"}`) or wrapped
/// (`{"type":"event","event":{...}}`); the wrapped payload is read when present.
/// A record's `time` is Unix milliseconds and output dates are Swift reference
/// seconds, matching `encode_item`.
pub fn conversation_items_json(records_json: &str) -> Result<String, String> {
    let root = parse_root(records_json).map_err(error_message)?;
    let records = match root {
        JsonValue::Array(records) => records,
        _ => return Err("expected a JSON array of SessionRecord values".to_string()),
    };
    let items = conversation_items(&records).map_err(error_message)?;
    encode_items_json(&items)
}

/// Group a `SessionMessagesResult` JSON object's `records` into `ConversationTurn` JSON.
///
/// Only `records` is read; other fields of the result object are ignored. The
/// records array is required and accepts bare or wrapped records, like
/// [`conversation_items_json`]. `mizarDeliverables` on `turn/end.data` is an
/// array of objects whose string `path` is trimmed of surrounding whitespace and
/// leading `./`; optional `description` (the wire key, not `detail`) is trimmed
/// and blank descriptions become absent. Output matches `encode_turns`.
pub fn conversation_turns_json(result_json: &str) -> Result<String, String> {
    let root = parse_root(result_json).map_err(error_message)?;
    let map = expect_object(&root, "result").map_err(error_message)?;
    let records = req_array(map, "records").map_err(error_message)?;
    let turns = conversation_turns(records).map_err(error_message)?;
    encode_turns_json(&turns)
}

/// Union two item lists by id; fresh wins on a collision.
pub fn merge_conversations_json(
    cached_items_json: &str,
    fresh_items_json: &str,
) -> Result<String, String> {
    let cached = decode_items_json(cached_items_json)?;
    let fresh = decode_items_json(fresh_items_json)?;
    let merged = merge_conversations(cached, fresh);
    encode_items_json(&merged)
}

/// Fold fresh turns into cached turns by id, then collapse and repair chains.
pub fn merge_turns_json(
    cached_turns_json: &str,
    fresh_turns_json: &str,
    preserving_known_items: bool,
) -> Result<String, String> {
    let cached = decode_turns_json(cached_turns_json)?;
    let fresh = decode_turns_json(fresh_turns_json)?;
    let merged = merge_turns(cached, fresh, preserving_known_items);
    encode_turns_json(&merged)
}

/// Merge items where the cached copy wins for every id it already holds.
pub fn merge_unknown_echo_json(
    cached_items_json: &str,
    fresh_items_json: &str,
) -> Result<String, String> {
    let cached = decode_items_json(cached_items_json)?;
    let fresh = decode_items_json(fresh_items_json)?;
    let merged = merge_unknown_echo(cached, fresh);
    encode_items_json(&merged)
}

/// Detect the first running turn superseded by a later turn.
///
/// Output is `{"turn": <ConversationTurn or null>, "beforeSeq": <int or null>}`.
pub fn stale_running_turn_json(turns_json: &str) -> Result<String, String> {
    let turns = decode_turns_json(turns_json)?;
    let stale = stale_running_turn(&turns);
    let mut object = BTreeMap::new();
    match stale {
        Some(stale) => {
            object.insert(
                "turn".to_string(),
                encode_turn(&stale.turn).map_err(error_message)?,
            );
            object.insert(
                "beforeSeq".to_string(),
                stale
                    .before_seq
                    .map(JsonValue::Integer)
                    .unwrap_or(JsonValue::Null),
            );
        }
        None => {
            object.insert("turn".to_string(), JsonValue::Null);
            object.insert("beforeSeq".to_string(), JsonValue::Null);
        }
    }
    Ok(JsonValue::Object(object).to_json())
}

/// Settle every stale running turn at the next turn's start.
pub fn settling_stale_runs_json(turns_json: &str) -> Result<String, String> {
    let turns = decode_turns_json(turns_json)?;
    let settled = settling_stale_runs(turns);
    encode_turns_json(&settled)
}

/// Settle every running turn when the host confirms the session stopped.
pub fn settling_confirmed_runs_json(
    turns_json: &str,
    end_reference_seconds: f64,
) -> Result<String, String> {
    let end = SwiftDate::from_reference_seconds(end_reference_seconds).map_err(error_message)?;
    let turns = decode_turns_json(turns_json)?;
    let settled = settling_confirmed_runs(turns, end);
    encode_turns_json(&settled)
}

/// Reattach page-edge prompts to the turn they started.
pub fn reclaim_stranded_prompts_json(turns_json: &str) -> Result<String, String> {
    let turns = decode_turns_json(turns_json)?;
    let reclaimed = reclaim_stranded_prompts(turns);
    encode_turns_json(&reclaimed)
}

/// Fold prompt-less continuation turns into the turn above them.
pub fn collapse_continuations_json(turns_json: &str) -> Result<String, String> {
    let turns = decode_turns_json(turns_json)?;
    let collapsed = collapse_continuations(turns);
    encode_turns_json(&collapsed)
}

/// Give over-folded chains their own steps back when standalone copies exist.
pub fn repairing_overfolded_chains_json(turns_json: &str) -> Result<String, String> {
    let turns = decode_turns_json(turns_json)?;
    let repaired = repairing_overfolded_chains(turns);
    encode_turns_json(&repaired)
}
