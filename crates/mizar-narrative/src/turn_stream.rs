//! Legacy host turn stream from iOS `TurnStream.swift`.
//!
//! State frames fold into status runs and body blocks. Waiting states stay a
//! line. This is the display fallback for a host that does not speak
//! `narrative.v1`, not the narrative reducer.

use std::collections::BTreeMap;

use mizar_protocol::{parse_json, Flags, JsonValue, SessionState, StateFrame};

use crate::DecodeError;

/// One status run or one body of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamBlock {
    pub id: i64,
    pub interval: u32,
    pub kind: StreamBlockKind,
    /// Work states inside a status run, in order, with adjacent duplicates skipped.
    pub states: Vec<SessionState>,
    pub text: String,
    pub is_final: bool,
}

/// `StreamBlock.kind` on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamBlockKind {
    Status,
    Body,
}

impl StreamBlockKind {
    fn as_wire(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Body => "body",
        }
    }

    fn from_wire(raw: &str) -> Option<Self> {
        match raw {
            "status" => Some(Self::Status),
            "body" => Some(Self::Body),
            _ => None,
        }
    }
}

impl StreamBlock {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "block")?;
        Ok(Self {
            id: req_i64(obj, "id", "block")?,
            interval: req_u32(obj, "interval", "block")?,
            kind: req_kind(obj, "block")?,
            states: req_states(obj, "block")?,
            text: req_string(obj, "text", "block")?,
            is_final: req_bool(obj, "isFinal", "block")?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        let states = self
            .states
            .iter()
            .map(|state| JsonValue::Integer(i64::from(state.code())))
            .collect();
        json_object(vec![
            ("id", JsonValue::Integer(self.id)),
            ("interval", JsonValue::Integer(i64::from(self.interval))),
            ("kind", JsonValue::String(self.kind.as_wire().to_string())),
            ("states", JsonValue::Array(states)),
            ("text", JsonValue::String(self.text.clone())),
            ("isFinal", JsonValue::Bool(self.is_final)),
        ])
    }

    pub fn to_json(&self) -> String {
        self.to_value().to_json()
    }
}

/// One journal row inside a [`StreamReplay`].
///
/// `state` stays a raw wire code. A code outside 0–15 is Swift's `.unknown`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamReplayEntry {
    pub interval: u32,
    pub state: u8,
    pub text: String,
    pub r#final: bool,
}

impl StreamReplayEntry {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "entry")?;
        Ok(Self {
            interval: req_u32(obj, "interval", "entry")?,
            state: req_u8(obj, "state", "entry")?,
            text: string_or_empty(obj, "text", "entry")?,
            r#final: bool_or(obj, "final", "entry", false)?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        json_object(vec![
            ("interval", JsonValue::Integer(i64::from(self.interval))),
            ("state", JsonValue::Integer(i64::from(self.state))),
            ("text", JsonValue::String(self.text.clone())),
            ("final", JsonValue::Bool(self.r#final)),
        ])
    }

    pub fn to_json(&self) -> String {
        self.to_value().to_json()
    }
}

/// The whole stream as a host replays it on connect.
///
/// Only `state` and `interval` are required. Missing `text` / `final` /
/// `textSeq` / `truncated` / `entries` use the Swift defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamReplay {
    pub session_id: Option<String>,
    pub turn: Option<i64>,
    pub state: u8,
    pub interval: u32,
    pub text_seq: u32,
    pub truncated: bool,
    pub entries: Vec<StreamReplayEntry>,
}

impl StreamReplay {
    pub fn from_json(text: &str) -> Result<Self, DecodeError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn from_value(value: &JsonValue) -> Result<Self, DecodeError> {
        let obj = object(value, "replay")?;
        Ok(Self {
            session_id: opt_string(obj, "sessionId", "replay")?,
            turn: opt_i64(obj, "turn", "replay")?,
            state: req_u8(obj, "state", "replay")?,
            interval: req_u32(obj, "interval", "replay")?,
            text_seq: u32_or(obj, "textSeq", "replay", 0)?,
            truncated: bool_or(obj, "truncated", "replay", false)?,
            entries: entries_or_empty(obj)?,
        })
    }

    pub fn to_value(&self) -> JsonValue {
        let mut fields = vec![
            ("state", JsonValue::Integer(i64::from(self.state))),
            ("interval", JsonValue::Integer(i64::from(self.interval))),
            ("textSeq", JsonValue::Integer(i64::from(self.text_seq))),
            ("truncated", JsonValue::Bool(self.truncated)),
            (
                "entries",
                JsonValue::Array(
                    self.entries
                        .iter()
                        .map(StreamReplayEntry::to_value)
                        .collect(),
                ),
            ),
        ];
        if let Some(session_id) = &self.session_id {
            fields.push(("sessionId", JsonValue::String(session_id.clone())));
        }
        if let Some(turn) = self.turn {
            fields.push(("turn", JsonValue::Integer(turn)));
        }
        json_object(fields)
    }

    pub fn to_json(&self) -> String {
        self.to_value().to_json()
    }
}

/// One turn's frames folded into drawable blocks.
///
/// Equality is what a person can see. `body_bytes` and `next_block_id` stay out,
/// and so does the body-writer cursor: two streams that draw the same compare
/// equal even when a different path built them.
#[derive(Debug, Clone)]
pub struct TurnStream {
    pub turn: Option<i64>,
    pub blocks: Vec<StreamBlock>,
    pub current: Option<SessionState>,
    pub current_interval: Option<u32>,
    pub waiting: Option<SessionState>,
    pub finished: bool,
    pub end_state: Option<SessionState>,
    pub disconnected: bool,
    pub truncated: bool,
    body_bytes: u64,
    body_block_id: Option<i64>,
    body_interval: Option<u32>,
    next_block_id: i64,
}

impl PartialEq for TurnStream {
    fn eq(&self, other: &Self) -> bool {
        self.turn == other.turn
            && self.blocks == other.blocks
            && self.current == other.current
            && self.current_interval == other.current_interval
            && self.waiting == other.waiting
            && self.finished == other.finished
            && self.end_state == other.end_state
            && self.disconnected == other.disconnected
            && self.truncated == other.truncated
    }
}

impl Eq for TurnStream {}

impl TurnStream {
    /// Longest history kept. Past this the oldest blocks fall off.
    pub const MAX_BLOCKS: usize = 200;

    pub fn new() -> Self {
        Self {
            turn: None,
            blocks: Vec::new(),
            current: None,
            current_interval: None,
            waiting: None,
            finished: false,
            end_state: None,
            disconnected: false,
            truncated: false,
            body_bytes: 0,
            body_block_id: None,
            body_interval: None,
            next_block_id: 1,
        }
    }

    /// Text of the body still being written. Empty once the turn has ended or
    /// the last block is a status run.
    pub fn live_text(&self) -> &str {
        if self.finished {
            return "";
        }
        match self.blocks.last() {
            Some(block) if block.kind == StreamBlockKind::Body => block.text.as_str(),
            _ => "",
        }
    }

    /// Apply one decoded frame. Returns whether anything visible changed.
    ///
    /// Idle draws nothing. A code outside 0–15 never reaches this method:
    /// [`StateFrame`] rejects it. Use [`Self::apply_code`] for that byte.
    pub fn apply(&mut self, frame: &StateFrame) -> bool {
        self.fold(
            Some(frame.state),
            frame.interval,
            frame.text_seq,
            frame.flags,
            &frame.text,
        )
    }

    /// Apply a raw wire code. `None` from [`SessionState::from_code`] is the
    /// Swift `.unknown` no-op: the screen does not change.
    pub fn apply_code(
        &mut self,
        code: u8,
        interval: u32,
        text_seq: u32,
        flags: Flags,
        text: &str,
    ) -> bool {
        self.fold(
            SessionState::from_code(code),
            interval,
            text_seq,
            flags,
            text,
        )
    }

    /// Rebuild the stream from a replay. Entries fold through [`Self::apply`].
    pub fn replace(&mut self, replay: &StreamReplay) {
        *self = Self::new();
        self.turn = replay.turn;
        self.truncated = replay.truncated;

        let mut previous: Option<u32> = None;
        let mut offset: u64 = 0;
        for entry in &replay.entries {
            let opens_interval = previous != Some(entry.interval);
            let mut bits = Flags::APPEND;
            let text_seq = if opens_interval {
                bits |= Flags::SNAPSHOT;
                0
            } else {
                u32::try_from(offset).unwrap_or(u32::MAX)
            };
            if entry.r#final {
                bits |= Flags::FINAL;
            }
            self.fold(
                SessionState::from_code(entry.state),
                entry.interval,
                text_seq,
                Flags::new(bits),
                &entry.text,
            );
            let added = entry.text.len() as u64;
            offset = if opens_interval {
                added
            } else {
                offset + added
            };
            previous = Some(entry.interval);
        }

        // `None` is an unknown code. Idle is `Some(Idle)`, not "unset".
        self.current = SessionState::from_code(replay.state);
        let landed = self.current_interval.unwrap_or(replay.interval);
        self.current_interval = Some(landed.max(replay.interval));
        self.body_bytes = u64::from(replay.text_seq);
        if self.current.is_some_and(is_terminal) {
            self.finished = true;
            self.end_state = self.current;
            self.waiting = None;
        }
    }

    /// The connection dropped. Content stays; the banner is drawn after it.
    pub fn mark_disconnected(&mut self) {
        self.disconnected = true;
    }

    /// The connection is back. Only the banner goes away.
    pub fn mark_reconnected(&mut self) {
        self.disconnected = false;
    }

    /// Empty the stream for the next turn. `None` keeps the turn already known.
    pub fn begin_turn(&mut self, turn: Option<i64>) {
        let carried = turn.or(self.turn);
        *self = Self::new();
        self.turn = carried;
    }

    fn fold(
        &mut self,
        state: Option<SessionState>,
        interval: u32,
        text_seq: u32,
        flags: Flags,
        text: &str,
    ) -> bool {
        let Some(state) = state else {
            return false;
        };
        if state == SessionState::Idle {
            return false;
        }
        if self
            .current_interval
            .is_some_and(|current| interval < current)
        {
            return false;
        }

        let mut resumed = false;
        if self.finished && !is_terminal(state) {
            self.finished = false;
            self.end_state = None;
            resumed = true;
        }

        let applied = match state {
            SessionState::Thinking
            | SessionState::Tool
            | SessionState::Editing
            | SessionState::Subagent
            | SessionState::Background
            | SessionState::Compacting
            | SessionState::Retrying
            | SessionState::Queued => self.apply_work(state, interval),
            SessionState::AwaitingApproval | SessionState::AwaitingUser => {
                self.apply_waiting(state, interval)
            }
            SessionState::StreamNarration | SessionState::StreamFinal => {
                self.apply_body(state, interval, text_seq, flags, text)
            }
            SessionState::Completed | SessionState::Failed | SessionState::Paused => {
                self.apply_end(state, interval)
            }
            SessionState::Idle => false,
        };
        applied || resumed
    }

    fn apply_work(&mut self, state: SessionState, interval: u32) -> bool {
        let mut changed = false;
        self.current_interval = Some(interval);
        self.current = Some(state);
        if self.waiting.is_some() {
            self.waiting = None;
            changed = true;
        }
        self.body_block_id = None;
        self.body_interval = None;

        if self.blocks.last().map(|block| block.kind) == Some(StreamBlockKind::Status) {
            let index = self.blocks.len() - 1;
            if self.blocks[index].states.last().copied() != Some(state) {
                self.blocks[index].states.push(state);
                changed = true;
            }
        } else {
            let id = self.take_id();
            self.blocks.push(StreamBlock {
                id,
                interval,
                kind: StreamBlockKind::Status,
                states: vec![state],
                text: String::new(),
                is_final: false,
            });
            self.trim();
            changed = true;
        }
        changed
    }

    fn apply_waiting(&mut self, state: SessionState, interval: u32) -> bool {
        self.current_interval = Some(interval);
        self.current = Some(state);
        if self.waiting == Some(state) {
            return false;
        }
        self.waiting = Some(state);
        true
    }

    fn apply_end(&mut self, state: SessionState, interval: u32) -> bool {
        let changed = self.waiting.is_some() || !self.finished || self.end_state != Some(state);
        self.current_interval = Some(interval);
        self.current = Some(state);
        self.waiting = None;
        self.finished = true;
        self.end_state = Some(state);
        self.body_block_id = None;
        self.body_interval = None;
        changed
    }

    fn apply_body(
        &mut self,
        state: SessionState,
        interval: u32,
        text_seq: u32,
        flags: Flags,
        text: &str,
    ) -> bool {
        let is_snapshot = flags.has(Flags::SNAPSHOT);
        let carries_text = flags.has(Flags::APPEND);
        let ends_here = flags.has(Flags::FINAL);
        let opens_interval = self.current_interval != Some(interval);

        let mut changed = false;
        self.current_interval = Some(interval);
        self.current = Some(state);
        if self.waiting.is_some() {
            self.waiting = None;
            changed = true;
        }

        if !is_snapshot && !ends_here && text.is_empty() {
            return changed;
        }
        if let Some(promoted) = self.promote_identical(state, interval, flags, text, opens_interval)
        {
            return promoted || changed;
        }
        if let Some(promoted) = self.promote_concatenated(state, interval, text, is_snapshot) {
            return promoted || changed;
        }
        if self.close_open_body(carries_text, ends_here, is_snapshot, text) {
            return true;
        }
        if carries_text && !is_snapshot && !self.append_lands(interval, text_seq) {
            return changed;
        }
        if is_snapshot && text.is_empty() {
            return changed;
        }
        self.write_body(state, interval, text, is_snapshot, carries_text, ends_here) || changed
    }

    /// A final answer that repeats the last body, byte for byte, confirms it.
    fn promote_identical(
        &mut self,
        state: SessionState,
        interval: u32,
        flags: Flags,
        text: &str,
        opens_interval: bool,
    ) -> Option<bool> {
        let repeats = flags.has(Flags::SNAPSHOT) || flags.has(Flags::FINAL);
        if state != SessionState::StreamFinal || !repeats || text.is_empty() {
            return None;
        }
        let matches = self.blocks.last().is_some_and(|block| {
            block.kind == StreamBlockKind::Body
                && block.text.as_str() == text
                && (!block.is_final || opens_interval)
        });
        if !matches {
            return None;
        }
        let index = self.blocks.len() - 1;
        let mut changed = false;
        if !self.blocks[index].is_final {
            self.blocks[index].is_final = true;
            changed = true;
        }
        self.track_body(index, interval);
        Some(changed)
    }

    /// An older host's final snapshot is the join of every non-final body.
    /// Exact join only: a suffix test would promote "好了" over "改好了".
    fn promote_concatenated(
        &mut self,
        state: SessionState,
        interval: u32,
        text: &str,
        is_snapshot: bool,
    ) -> Option<bool> {
        if state != SessionState::StreamFinal || !is_snapshot || text.is_empty() {
            return None;
        }
        let last_is_body = self
            .blocks
            .last()
            .is_some_and(|block| block.kind == StreamBlockKind::Body && !block.text.is_empty());
        if !last_is_body || self.open_body_text() != text {
            return None;
        }
        let index = self.blocks.len() - 1;
        let mut changed = false;
        if !self.blocks[index].is_final {
            self.blocks[index].is_final = true;
            changed = true;
        }
        self.track_body(index, interval);
        Some(changed)
    }

    fn close_open_body(
        &mut self,
        carries_text: bool,
        ends_here: bool,
        is_snapshot: bool,
        text: &str,
    ) -> bool {
        if !ends_here || carries_text || !text.is_empty() || is_snapshot {
            return false;
        }
        let Some(index) = self
            .blocks
            .iter()
            .rposition(|block| block.kind == StreamBlockKind::Body)
        else {
            return false;
        };
        if self.blocks[index].is_final {
            return false;
        }
        self.blocks[index].is_final = true;
        true
    }

    fn append_lands(&self, interval: u32, text_seq: u32) -> bool {
        let expected = if self.body_target(interval).is_some() {
            self.body_bytes
        } else {
            0
        };
        u64::from(text_seq) == expected
    }

    fn write_body(
        &mut self,
        state: SessionState,
        interval: u32,
        text: &str,
        is_snapshot: bool,
        carries_text: bool,
        ends_here: bool,
    ) -> bool {
        let mut changed = false;
        let index = if let Some(existing) = self.body_target(interval) {
            existing
        } else {
            let id = self.open_body(state, interval);
            match self.index_of(id) {
                Some(index) => {
                    changed = true;
                    index
                }
                None => return true,
            }
        };

        if is_snapshot {
            if self.blocks[index].text.as_str() != text {
                self.blocks[index].text = text.to_string();
                changed = true;
            }
            self.body_bytes = text.len() as u64;
        } else if carries_text && !text.is_empty() {
            self.blocks[index].text.push_str(text);
            self.body_bytes += text.len() as u64;
            changed = true;
        }
        if ends_here && !self.blocks[index].is_final {
            self.blocks[index].is_final = true;
            changed = true;
        }
        changed
    }

    fn open_body(&mut self, state: SessionState, interval: u32) -> i64 {
        let id = self.take_id();
        self.blocks.push(StreamBlock {
            id,
            interval,
            kind: StreamBlockKind::Body,
            states: Vec::new(),
            text: String::new(),
            // A body opened by `streamFinal` is already the answer.
            is_final: state == SessionState::StreamFinal,
        });
        self.body_bytes = 0;
        self.body_block_id = Some(id);
        self.body_interval = Some(interval);
        self.trim();
        id
    }

    fn track_body(&mut self, index: usize, interval: u32) {
        self.body_block_id = Some(self.blocks[index].id);
        self.body_interval = Some(interval);
        self.body_bytes = self.blocks[index].text.len() as u64;
    }

    fn open_body_text(&self) -> String {
        self.blocks
            .iter()
            .filter(|block| block.kind == StreamBlockKind::Body && !block.is_final)
            .map(|block| block.text.as_str())
            .collect()
    }

    fn body_target(&self, interval: u32) -> Option<usize> {
        let id = self.body_block_id?;
        if self.body_interval != Some(interval) {
            return None;
        }
        self.index_of(id)
    }

    fn index_of(&self, id: i64) -> Option<usize> {
        self.blocks.iter().position(|block| block.id == id)
    }

    fn take_id(&mut self) -> i64 {
        let id = self.next_block_id;
        self.next_block_id += 1;
        id
    }

    fn trim(&mut self) {
        if self.blocks.len() > Self::MAX_BLOCKS {
            let overflow = self.blocks.len() - Self::MAX_BLOCKS;
            self.blocks.drain(..overflow);
            self.truncated = true;
        }
        if let Some(id) = self.body_block_id {
            if self.index_of(id).is_none() {
                self.body_block_id = None;
                self.body_interval = None;
            }
        }
    }
}

impl Default for TurnStream {
    fn default() -> Self {
        Self::new()
    }
}

fn is_terminal(state: SessionState) -> bool {
    matches!(
        state,
        SessionState::Completed | SessionState::Failed | SessionState::Paused
    )
}

fn parse_root(text: &str) -> Result<JsonValue, DecodeError> {
    parse_json(text).map_err(|_| DecodeError {
        path: "<root>".to_string(),
        message: "invalid JSON",
    })
}

fn object<'a>(
    value: &'a JsonValue,
    path: &'static str,
) -> Result<&'a BTreeMap<String, JsonValue>, DecodeError> {
    match value {
        JsonValue::Object(map) => Ok(map),
        _ => Err(DecodeError {
            path: path.to_string(),
            message: "expected object",
        }),
    }
}

fn json_object(fields: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn field_error(path: &str, key: &str, message: &'static str) -> DecodeError {
    DecodeError {
        path: format!("{path}.{key}"),
        message,
    }
}

fn integer(value: &JsonValue) -> Option<i64> {
    match value {
        JsonValue::Integer(integer) => Some(*integer),
        _ => None,
    }
}

fn req_i64(obj: &BTreeMap<String, JsonValue>, key: &str, path: &str) -> Result<i64, DecodeError> {
    obj.get(key)
        .and_then(integer)
        .ok_or_else(|| field_error(path, key, "expected i64"))
}

fn opt_i64(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
) -> Result<Option<i64>, DecodeError> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(value) => integer(value)
            .map(Some)
            .ok_or_else(|| field_error(path, key, "expected i64")),
    }
}

fn req_u32(obj: &BTreeMap<String, JsonValue>, key: &str, path: &str) -> Result<u32, DecodeError> {
    match obj.get(key).and_then(integer) {
        Some(value) => u32::try_from(value).map_err(|_| field_error(path, key, "expected u32")),
        None => Err(field_error(path, key, "expected u32")),
    }
}

fn u32_or(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
    default: u32,
) -> Result<u32, DecodeError> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(default),
        Some(value) => match integer(value) {
            Some(integer) => {
                u32::try_from(integer).map_err(|_| field_error(path, key, "expected u32"))
            }
            None => Err(field_error(path, key, "expected u32")),
        },
    }
}

fn req_u8(obj: &BTreeMap<String, JsonValue>, key: &str, path: &str) -> Result<u8, DecodeError> {
    match obj.get(key).and_then(integer) {
        Some(value) => u8::try_from(value).map_err(|_| field_error(path, key, "expected u8")),
        None => Err(field_error(path, key, "expected u8")),
    }
}

fn req_string(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
) -> Result<String, DecodeError> {
    match obj.get(key) {
        Some(JsonValue::String(value)) => Ok(value.clone()),
        _ => Err(field_error(path, key, "expected string")),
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
        Some(_) => Err(field_error(path, key, "expected string")),
    }
}

fn string_or_empty(
    obj: &BTreeMap<String, JsonValue>,
    key: &str,
    path: &str,
) -> Result<String, DecodeError> {
    match obj.get(key) {
        None | Some(JsonValue::Null) => Ok(String::new()),
        Some(JsonValue::String(value)) => Ok(value.clone()),
        Some(_) => Err(field_error(path, key, "expected string")),
    }
}

fn req_bool(obj: &BTreeMap<String, JsonValue>, key: &str, path: &str) -> Result<bool, DecodeError> {
    match obj.get(key) {
        Some(JsonValue::Bool(value)) => Ok(*value),
        _ => Err(field_error(path, key, "expected bool")),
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
        Some(_) => Err(field_error(path, key, "expected bool")),
    }
}

fn req_kind(obj: &BTreeMap<String, JsonValue>, path: &str) -> Result<StreamBlockKind, DecodeError> {
    match obj.get("kind") {
        Some(JsonValue::String(value)) => StreamBlockKind::from_wire(value)
            .ok_or_else(|| field_error(path, "kind", "expected status or body")),
        _ => Err(field_error(path, "kind", "expected status or body")),
    }
}

fn req_states(
    obj: &BTreeMap<String, JsonValue>,
    path: &str,
) -> Result<Vec<SessionState>, DecodeError> {
    let Some(JsonValue::Array(items)) = obj.get("states") else {
        return Err(field_error(path, "states", "expected array"));
    };
    items
        .iter()
        .map(|item| {
            let code = integer(item)
                .and_then(|value| u8::try_from(value).ok())
                .ok_or_else(|| field_error(path, "states", "expected state code"))?;
            SessionState::from_code(code)
                .ok_or_else(|| field_error(path, "states", "unknown state"))
        })
        .collect()
}

fn entries_or_empty(
    obj: &BTreeMap<String, JsonValue>,
) -> Result<Vec<StreamReplayEntry>, DecodeError> {
    match obj.get("entries") {
        None | Some(JsonValue::Null) => Ok(Vec::new()),
        Some(JsonValue::Array(items)) => items.iter().map(StreamReplayEntry::from_value).collect(),
        Some(_) => Err(field_error("replay", "entries", "expected array")),
    }
}
