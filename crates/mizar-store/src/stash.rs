//! `MizarStash/<host>/<session>.json`, a JSON array of `StashedReplay`.
//!
//! `replay` is a `StreamReplay`: `state` and `interval` are required, and a
//! missing `textSeq`, `truncated`, or `entries` means zero, false, and empty.
//! Entry `text` and `final` default the same way. Expired rows are not deleted;
//! [`unexpired_stash`] is the pure filter the loader applies in memory.

use std::path::{Path, PathBuf};

use mizar_protocol::JsonValue;

use crate::date::SwiftDate;
use crate::error::StoreError;
use crate::io::{atomic_write, read_optional};
use crate::jsonext::{
    bool_or, decode_array, expect_object, json_bool, json_i64, json_str, opt_date, opt_i64,
    opt_str, parse_root, render, req_date, req_i64, req_str, req_u32, req_u8, string_or, u32_or,
    ObjectBuilder,
};
use crate::paths::escape_stash;

/// Application Support folder name.
pub const STASH_DIRECTORY: &str = "MizarStash";

/// Seven days, the lifetime `StashReplayStore` uses by default.
pub const STASH_LIFETIME_SECS: f64 = 7.0 * 24.0 * 60.0 * 60.0;

#[derive(Debug, Clone, PartialEq)]
pub struct StreamReplayEntry {
    pub interval: u32,
    pub state: u8,
    pub text: String,
    /// JSON key `final`.
    pub is_final: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StreamReplay {
    pub session_id: Option<String>,
    pub turn: Option<i64>,
    pub state: u8,
    pub interval: u32,
    pub text_seq: u32,
    pub truncated: bool,
    pub entries: Vec<StreamReplayEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StashedReplay {
    pub host_id: String,
    pub session_id: String,
    pub turn: i64,
    pub epoch: i64,
    pub replay: StreamReplay,
    pub ended_at: Option<SwiftDate>,
    pub bundle_id: String,
    /// Relay bundle creation time, epoch milliseconds, not a Swift `Date`.
    pub created_at: i64,
    pub stored_at: SwiftDate,
}

/// `{directory}/{host}/{session}.json`.
pub fn stash_path(directory: &Path, host_id: &str, session_id: &str) -> PathBuf {
    directory
        .join(escape_stash(host_id))
        .join(format!("{}.json", escape_stash(session_id)))
}

pub fn encode_stash(records: &[StashedReplay]) -> Result<String, StoreError> {
    let mut items = Vec::with_capacity(records.len());
    for record in records {
        items.push(encode_record(record)?);
    }
    render(Ok(JsonValue::Array(items)))
}

pub fn decode_stash(text: &str) -> Result<Vec<StashedReplay>, StoreError> {
    match parse_root(text)? {
        JsonValue::Array(items) => decode_array(&items, decode_record),
        _ => Err(StoreError::Field("stash")),
    }
}

/// Missing file is an empty list. Records are returned in file order, including expired ones.
pub fn load_stash(
    directory: &Path,
    host_id: &str,
    session_id: &str,
) -> Result<Vec<StashedReplay>, StoreError> {
    match read_optional(&stash_path(directory, host_id, session_id))? {
        None => Ok(Vec::new()),
        Some(text) => decode_stash(&text),
    }
}

pub fn store_stash(
    directory: &Path,
    host_id: &str,
    session_id: &str,
    records: &[StashedReplay],
) -> Result<(), StoreError> {
    let json = encode_stash(records)?;
    atomic_write(&stash_path(directory, host_id, session_id), json.as_bytes())
}

/// Records whose `storedAt` is strictly after `now - lifetime`, oldest turn first not applied.
///
/// The comparison matches `storedAt > cutoff`. Equal to the cutoff is expired.
pub fn unexpired_stash(
    records: &[StashedReplay],
    now: SwiftDate,
    lifetime_secs: f64,
) -> Vec<&StashedReplay> {
    let cutoff = now.reference_seconds - lifetime_secs;
    records
        .iter()
        .filter(|record| record.stored_at.reference_seconds > cutoff)
        .collect()
}

fn decode_record(value: &JsonValue) -> Result<StashedReplay, StoreError> {
    let map = expect_object(value, "stash")?;
    let replay = match map.get("replay") {
        Some(value) => decode_replay(value)?,
        None => return Err(StoreError::Field("replay")),
    };
    Ok(StashedReplay {
        host_id: req_str(map, "hostId")?,
        session_id: req_str(map, "sessionId")?,
        turn: req_i64(map, "turn")?,
        epoch: req_i64(map, "epoch")?,
        replay,
        ended_at: opt_date(map, "endedAt")?,
        bundle_id: req_str(map, "bundleId")?,
        created_at: req_i64(map, "createdAt")?,
        stored_at: req_date(map, "storedAt")?,
    })
}

fn decode_replay(value: &JsonValue) -> Result<StreamReplay, StoreError> {
    let map = expect_object(value, "replay")?;
    Ok(StreamReplay {
        session_id: opt_str(map, "sessionId")?,
        turn: opt_i64(map, "turn")?,
        state: req_u8(map, "state")?,
        interval: req_u32(map, "interval")?,
        text_seq: u32_or(map, "textSeq", 0)?,
        truncated: bool_or(map, "truncated", false)?,
        entries: match crate::jsonext::opt_array(map, "entries")? {
            Some(items) => decode_array(items, decode_entry)?,
            None => Vec::new(),
        },
    })
}

fn decode_entry(value: &JsonValue) -> Result<StreamReplayEntry, StoreError> {
    let map = expect_object(value, "entries")?;
    Ok(StreamReplayEntry {
        interval: req_u32(map, "interval")?,
        state: req_u8(map, "state")?,
        text: string_or(map, "text", "")?,
        is_final: bool_or(map, "final", false)?,
    })
}

fn encode_record(record: &StashedReplay) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.field("hostId", json_str(&record.host_id));
    object.field("sessionId", json_str(&record.session_id));
    object.field("turn", json_i64(record.turn));
    object.field("epoch", json_i64(record.epoch));
    object.field("replay", encode_replay(&record.replay)?);
    if let Some(ended) = record.ended_at {
        object.field("endedAt", ended.to_json("endedAt")?);
    }
    object.field("bundleId", json_str(&record.bundle_id));
    object.field("createdAt", json_i64(record.created_at));
    object.field("storedAt", record.stored_at.to_json("storedAt")?);
    Ok(object.finish())
}

fn encode_replay(replay: &StreamReplay) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.optional("sessionId", replay.session_id.as_deref().map(json_str));
    object.optional("turn", replay.turn.map(json_i64));
    object.field("state", json_i64(i64::from(replay.state)));
    object.field("interval", json_i64(i64::from(replay.interval)));
    object.field("textSeq", json_i64(i64::from(replay.text_seq)));
    object.field("truncated", json_bool(replay.truncated));
    let mut entries = Vec::with_capacity(replay.entries.len());
    for entry in &replay.entries {
        let mut nested = ObjectBuilder::new();
        nested.field("interval", json_i64(i64::from(entry.interval)));
        nested.field("state", json_i64(i64::from(entry.state)));
        nested.field("text", json_str(&entry.text));
        nested.field("final", json_bool(entry.is_final));
        entries.push(nested.finish());
    }
    object.field("entries", JsonValue::Array(entries));
    Ok(object.finish())
}
