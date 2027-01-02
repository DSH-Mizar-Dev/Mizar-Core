//! Coarse-grained in-memory content-revision sync state owner.
//!
//! Ported from `AppModel`'s trusted content-revision sections. The shell still
//! owns the async TaskGroup, conversation-cache I/O, network page reads and row
//! validity checks; this module owns the state and every decision around those
//! awaits:
//!
//! - the adopted directory identity and observed catalog tokens,
//! - deduplicated pending/order/active job queues and the drain gate,
//! - page admission verdicts (`fresh` / `unknown` / `refused`),
//! - completion proofs and their monotonic sequence,
//! - invalidation when the directory identity changes or is cleared.
//!
//! Tokens follow the Swift split exactly:
//! - [`verified_content_revision`] trims whitespace/newlines only to decide
//!   emptiness and then returns the trimmed text (schedule keys, row checks,
//!   source revisions).
//! - [`literal_revision`] trims only for the emptiness test and otherwise keeps
//!   the original string byte for byte (page admission, baselines).
//!
//! JSON methods use the coarse shapes the shell is expected to pass in and read
//! back. This is a plain `Send + Sync` Rust type; a later FFI slice can export
//! it as a UniFFI object without changing the state machine.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Mutex, MutexGuard};

use mizar_protocol::JsonValue;

use crate::error::StoreError;
use crate::jsonext::{
    expect_object, json_bool, json_i64, json_str, opt_bool, opt_str, parse_root, req_array,
    req_bool, req_str, string_or, ObjectBuilder,
};

/// How many revision re-stages may run at once (`contentRevisionSyncConcurrency`).
pub const CONTENT_REVISION_SYNC_CONCURRENCY: u32 = 3;

/// Swift `CharacterSet.whitespacesAndNewlines`, including U+200B, which Rust's
/// `char::is_whitespace` does not consider whitespace.
fn is_revision_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200B}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// `AppModel.verifiedContentRevision(_:)`.
///
/// A whitespace-only value names no revision. Anything else is trimmed and
/// returned, so the same textual token with surrounding whitespace collapses
/// to one key/row revision.
pub fn verified_content_revision(value: Option<&str>) -> Option<String> {
    let value = value?;
    let trimmed = value.trim_matches(is_revision_whitespace);
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// `AppModel.literalRevision(_:)`.
///
/// Whitespace-only (or absent) means no revision. Anything else is returned
/// byte for byte: later comparisons are literal string equality with no
/// case folding and no trimming.
pub fn literal_revision(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value.trim_matches(is_revision_whitespace).is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// How a page stands against the verified revision stored now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageRevisionVerdict {
    /// Fold in with the ordinary fresh-wins merge.
    Fresh,
    /// Fold in only the item ids the cache does not already hold.
    Unknown,
    /// Drop the whole page; nothing it carries may change.
    Refused,
}

impl PageRevisionVerdict {
    /// Wire/JSON name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Unknown => "unknown",
            Self::Refused => "refused",
        }
    }

    /// Whether any part of the page may be folded in.
    pub fn accepts(self) -> bool {
        !matches!(self, Self::Refused)
    }

    /// Whether the merge must preserve cached same-id items.
    pub fn preserves_known_items(self) -> bool {
        matches!(self, Self::Unknown)
    }
}

/// `AppModel.pageVerdict(_:over:baseline:)`.
///
/// - No proven stored token (absent, null, or whitespace): every page is fresh.
/// - Stored token and the page echoes the same literal token: fresh, whichever
///   revision the request started from.
/// - Stored token and the page echoes a different literal token: refused.
/// - Stored token and the page echoes nothing (absent/null/whitespace): admitted
///   as `unknown` only when the baseline captured before the request is still
///   the stored literal token; otherwise refused.
pub fn page_verdict(
    page_revision: Option<&str>,
    known_revision: Option<&str>,
    baseline_revision: Option<&str>,
) -> PageRevisionVerdict {
    let Some(current) = literal_revision(known_revision) else {
        return PageRevisionVerdict::Fresh;
    };
    let Some(echoed) = literal_revision(page_revision) else {
        return if literal_revision(baseline_revision).as_deref() == Some(current.as_str()) {
            PageRevisionVerdict::Unknown
        } else {
            PageRevisionVerdict::Refused
        };
    };
    if echoed == current {
        PageRevisionVerdict::Fresh
    } else {
        PageRevisionVerdict::Refused
    }
}

/// The content-revision branch of `AppModel.sessionRebuildRowsMatchSource`.
///
/// Both sides use [`verified_content_revision`] (trimmed text). When neither
/// names a revision, `updatedAt` decides; when only one names one, the rows do
/// not match.
pub fn source_revisions_match(
    current_revision: Option<&str>,
    captured_revision: Option<&str>,
    current_updated_at: f64,
    captured_updated_at: f64,
) -> bool {
    match (
        verified_content_revision(current_revision),
        verified_content_revision(captured_revision),
    ) {
        (Some(current), Some(captured)) => current == captured,
        (None, None) => current_updated_at == captured_updated_at,
        _ => false,
    }
}

/// The fields of `AppModel.SessionDirectoryIdentity`, in Swift property order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionDirectoryIdentity {
    pub host_id: String,
    pub engine: Option<String>,
    pub server_mode: String,
    pub origin: String,
    pub account_id: Option<String>,
    pub selection_generation: u64,
    pub directory_generation: u64,
}

impl SessionDirectoryIdentity {
    /// Decode the camel-case JSON object the shell passes in.
    ///
    /// `hostId` is required. The engine/account optionals may be absent or
    /// null, and legacy/partial callers that omit `serverMode`, `origin` or a
    /// generation get empty strings / zero for those fields, which still
    /// compare deterministically across schedules.
    pub fn from_value(value: &JsonValue) -> Result<Self, StoreError> {
        let map = expect_object(value, "directory")?;
        Ok(Self {
            host_id: req_str(map, "hostId")?,
            engine: opt_str(map, "engine")?,
            server_mode: string_or(map, "serverMode", "")?,
            origin: string_or(map, "origin", "")?,
            account_id: opt_str(map, "accountId")?,
            selection_generation: opt_uint(map, "selectionGeneration")?.unwrap_or(0),
            directory_generation: opt_uint(map, "directoryGeneration")?.unwrap_or(0),
        })
    }

    /// Decode one JSON string.
    pub fn from_json(text: &str) -> Result<Self, StoreError> {
        Self::from_value(&parse_root(text)?)
    }

    /// Encode the same shape; absent optionals are omitted like `Codable`.
    pub fn to_value(&self) -> JsonValue {
        let mut object = ObjectBuilder::new();
        object.field("hostId", json_str(&self.host_id));
        object.optional("engine", self.engine.as_deref().map(json_str));
        object.field("serverMode", json_str(&self.server_mode));
        object.field("origin", json_str(&self.origin));
        object.optional("accountId", self.account_id.as_deref().map(json_str));
        object.field("selectionGeneration", json_uint(self.selection_generation));
        object.field("directoryGeneration", json_uint(self.directory_generation));
        object.finish()
    }

    /// Encode one JSON string.
    pub fn to_json(&self) -> String {
        self.to_value().to_json()
    }
}

/// One exact body re-stage: this directory, this session, this revision.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentRevisionSyncKey {
    pub directory: SessionDirectoryIdentity,
    pub session_id: String,
    pub revision: String,
}

impl ContentRevisionSyncKey {
    pub fn from_value(value: &JsonValue) -> Result<Self, StoreError> {
        let map = expect_object(value, "key")?;
        let directory_value = map
            .get("directory")
            .ok_or(StoreError::Field("key.directory"))?;
        Ok(Self {
            directory: SessionDirectoryIdentity::from_value(directory_value)?,
            session_id: req_str(map, "sessionId")?,
            revision: req_str(map, "revision")?,
        })
    }

    pub fn from_json(text: &str) -> Result<Self, StoreError> {
        Self::from_value(&parse_root(text)?)
    }

    pub fn to_value(&self) -> JsonValue {
        let mut object = ObjectBuilder::new();
        object.field("directory", self.directory.to_value());
        object.field("sessionId", json_str(&self.session_id));
        object.field("revision", json_str(&self.revision));
        object.finish()
    }

    pub fn to_json(&self) -> String {
        self.to_value().to_json()
    }
}

/// A durable proof that one session's body carries one exact revision.
///
/// `sequence` makes two proofs of the same revision distinct; it never resets
/// across directory switches or invalidations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentRevisionCompletion {
    pub revision: String,
    pub sequence: u64,
}

impl ContentRevisionCompletion {
    pub fn to_value(&self) -> JsonValue {
        let mut object = ObjectBuilder::new();
        object.field("revision", json_str(&self.revision));
        object.field("sequence", json_uint(self.sequence));
        object.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CompletionKey {
    directory: SessionDirectoryIdentity,
    session_id: String,
}

#[derive(Debug, Default)]
struct State {
    directory: Option<SessionDirectoryIdentity>,
    observed: BTreeMap<String, String>,
    pending: BTreeSet<ContentRevisionSyncKey>,
    order: VecDeque<ContentRevisionSyncKey>,
    active: BTreeSet<ContentRevisionSyncKey>,
    completions: BTreeMap<CompletionKey, ContentRevisionCompletion>,
    completion_sequence: u64,
    draining: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ClearedCounts {
    observed: usize,
    pending: usize,
    order: usize,
    completions: usize,
}

impl State {
    /// A different directory is a different world: observations, queue and
    /// proofs belong to the old scope. Active keys stay so in-flight tasks keep
    /// occupying their concurrency slot until `finish_job` releases them, and
    /// the completion sequence stays monotonic.
    fn clear_scoped(&mut self) -> ClearedCounts {
        let counts = ClearedCounts {
            observed: self.observed.len(),
            pending: self.pending.len(),
            order: self.order.len(),
            completions: self.completions.len(),
        };
        self.observed.clear();
        self.pending.clear();
        self.order.clear();
        self.completions.clear();
        counts
    }
}

/// The shell's content-revision sync state owner.
#[derive(Debug, Default)]
pub struct ContentRevisionSyncCore {
    inner: Mutex<State>,
}

impl ContentRevisionSyncCore {
    /// An empty scope with no directory adopted.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // -----------------------------------------------------------------------
    // Page admission
    // -----------------------------------------------------------------------

    /// JSON form of the free [`page_verdict`] rule (also used by the FFI
    /// wrapper's `page_verdict` method).
    ///
    /// Request: `{"pageRevision": string|null?, "knownRevision": string|null?,
    /// "baselineRevision": string|null?}` (missing fields are `null`).
    /// Response: `{"verdict":"fresh"|"unknown"|"refused", "accepted": bool,
    /// "preserveKnownItems": bool}`.
    pub fn page_verdict(&self, request_json: &str) -> Result<String, StoreError> {
        self.page_verdict_json(request_json)
    }

    /// JSON form of [`page_verdict`].
    ///
    /// Request: `{"pageRevision": string|null?, "knownRevision": string|null?,
    /// "baselineRevision": string|null?}` (missing fields are `null`).
    /// Response: `{"verdict":"fresh"|"unknown"|"refused", "accepted": bool,
    /// "preserveKnownItems": bool}`.
    pub fn page_verdict_json(&self, request_json: &str) -> Result<String, StoreError> {
        let root = parse_root(request_json)?;
        let map = expect_object(&root, "pageVerdict")?;
        let page = opt_str(map, "pageRevision")?;
        let known = opt_str(map, "knownRevision")?;
        let baseline = opt_str(map, "baselineRevision")?;
        let verdict = page_verdict(page.as_deref(), known.as_deref(), baseline.as_deref());
        let mut object = ObjectBuilder::new();
        object.field("verdict", json_str(verdict.as_str()));
        object.field("accepted", json_bool(verdict.accepts()));
        object.field(
            "preserveKnownItems",
            json_bool(verdict.preserves_known_items()),
        );
        Ok(object.finish().to_json())
    }

    // -----------------------------------------------------------------------
    // Scheduling
    // -----------------------------------------------------------------------

    /// `AppModel.scheduleContentRevisionSyncs(directory:activeRows:)`.
    ///
    /// Request: `{"directory": <SessionDirectoryIdentity>, "activeRows":
    /// [{"sessionId": string, "contentRevision": string|null?, "isSubagent":
    /// bool?, "origin": string?}]}`. When `isSubagent` is omitted, a row is a
    /// subagent exactly when `origin == "subagent"` (the `SessionRow` computed
    /// property), so directory-core row JSON can be passed through.
    ///
    /// Response: `{"directoryChanged", "firstObservation", "discovered":
    /// [key], "retried": [key], "queued": [key], "queuedCount", "hasQueued",
    /// "pendingCount", "orderCount", "activeCount", "completionCount",
    /// "draining", "shouldStartDrain"}`. `queued` is the concatenation of the
    /// keys newly appended by this call (`discovered` then `retried`);
    /// `hasQueued` is whether the order queue is non-empty, and
    /// `shouldStartDrain` additionally requires the drain gate to be open.
    pub fn schedule_json(&self, request_json: &str) -> Result<String, StoreError> {
        let root = parse_root(request_json)?;
        let map = expect_object(&root, "schedule")?;
        let directory_value = map.get("directory").ok_or(StoreError::Field("directory"))?;
        let row_values = req_array(map, "activeRows")?;
        self.schedule_value(directory_value, row_values)
    }

    /// FFI-shaped two-argument schedule: `directory_json` is a directory
    /// identity object and `active_rows_json` is the row array.
    pub fn schedule(
        &self,
        directory_json: &str,
        active_rows_json: &str,
    ) -> Result<String, StoreError> {
        let directory_value = parse_root(directory_json)?;
        let rows_root = parse_root(active_rows_json)?;
        let JsonValue::Array(row_values) = rows_root else {
            return Err(StoreError::Field("activeRows"));
        };
        self.schedule_value(&directory_value, &row_values)
    }

    fn schedule_value(
        &self,
        directory_value: &JsonValue,
        row_values: &[JsonValue],
    ) -> Result<String, StoreError> {
        let directory = SessionDirectoryIdentity::from_value(directory_value)?;
        let mut rows = Vec::with_capacity(row_values.len());
        for value in row_values {
            let row = expect_object(value, "activeRows")?;
            let session_id = req_str(row, "sessionId")?;
            let explicit_subagent = opt_bool(row, "isSubagent")?;
            let origin = opt_str(row, "origin")?;
            let is_subagent = explicit_subagent.unwrap_or(origin.as_deref() == Some("subagent"));
            let content_revision = opt_str(row, "contentRevision")?;
            rows.push((session_id, is_subagent, content_revision));
        }

        let mut state = self.lock();
        let directory_changed = state.directory.as_ref() != Some(&directory);
        if directory_changed {
            state.directory = Some(directory.clone());
            state.clear_scoped();
        }

        let previous = state.observed.clone();
        let first_observation = previous.is_empty();
        let mut observed = previous;
        let mut live = BTreeSet::new();
        let mut discovered = Vec::new();
        for (session_id, is_subagent, content_revision) in rows {
            if is_subagent {
                continue;
            }
            live.insert(session_id.clone());
            let Some(revision) = verified_content_revision(content_revision.as_deref()) else {
                observed.remove(&session_id);
                continue;
            };
            let changed = first_observation || observed.get(&session_id) != Some(&revision);
            observed.insert(session_id.clone(), revision.clone());
            if !changed {
                continue;
            }
            let key = ContentRevisionSyncKey {
                directory: directory.clone(),
                session_id,
                revision,
            };
            if state.active.contains(&key) {
                continue;
            }
            if state.pending.insert(key.clone()) {
                state.order.push_back(key.clone());
                discovered.push(key);
            }
        }
        observed.retain(|session_id, _| live.contains(session_id));
        state.observed = observed;

        // A failed or conflicted attempt stays pending; this same-scope refresh
        // is its next chance. Swift orders this pass by (sessionId, revision).
        let mut queued: BTreeSet<ContentRevisionSyncKey> = state.order.iter().cloned().collect();
        let mut pending_sorted: Vec<ContentRevisionSyncKey> =
            state.pending.iter().cloned().collect();
        pending_sorted.sort_by(|left, right| {
            (&left.session_id, &left.revision).cmp(&(&right.session_id, &right.revision))
        });
        let mut retried = Vec::new();
        for key in pending_sorted {
            if key.directory != directory {
                continue;
            }
            if queued.contains(&key) || state.active.contains(&key) {
                continue;
            }
            state.order.push_back(key.clone());
            queued.insert(key.clone());
            retried.push(key);
        }

        let mut queued_now = discovered.clone();
        queued_now.extend(retried.iter().cloned());
        let has_queued = !state.order.is_empty();
        let should_start_drain = !state.draining && has_queued;
        let mut object = ObjectBuilder::new();
        object.field("directoryChanged", json_bool(directory_changed));
        object.field("firstObservation", json_bool(first_observation));
        object.field("discovered", encode_key_slice(&discovered));
        object.field("retried", encode_key_slice(&retried));
        object.field("queued", encode_key_slice(&queued_now));
        object.field("queuedCount", json_len(queued_now.len()));
        object.field("hasQueued", json_bool(has_queued));
        object.field("pendingCount", json_len(state.pending.len()));
        object.field("orderCount", json_len(state.order.len()));
        object.field("activeCount", json_len(state.active.len()));
        object.field("completionCount", json_len(state.completions.len()));
        object.field("draining", json_bool(state.draining));
        object.field("shouldStartDrain", json_bool(should_start_drain));
        Ok(object.finish().to_json())
    }

    /// `AppModel.startContentRevisionSyncsIfNeeded`.
    ///
    /// Returns true when the caller should spawn one drain task; only the first
    /// caller while idle with a non-empty order wins.
    pub fn start_drain(&self) -> bool {
        let mut state = self.lock();
        if state.draining || state.order.is_empty() {
            false
        } else {
            state.draining = true;
            true
        }
    }

    /// JSON form of [`Self::start_drain`]: `{"started": bool}`.
    pub fn start_drain_json(&self) -> String {
        let started = self.start_drain();
        let mut object = ObjectBuilder::new();
        object.field("started", json_bool(started));
        object.finish().to_json()
    }

    /// Clear the drain gate after the TaskGroup drained.
    ///
    /// Returns whether the caller should immediately check
    /// [`Self::start_drain`] again because an answer landed while the last task
    /// was finishing.
    pub fn finish_drain(&self) -> bool {
        let mut state = self.lock();
        state.draining = false;
        !state.order.is_empty()
    }

    /// JSON form of [`Self::finish_drain`]: `{"shouldRestart": bool}`.
    pub fn finish_drain_json(&self) -> String {
        let should_restart = self.finish_drain();
        let mut object = ObjectBuilder::new();
        object.field("shouldRestart", json_bool(should_restart));
        object.finish().to_json()
    }

    /// `nextContentRevisionSync()` followed by inserting the key into
    /// `activeContentRevisionSyncs`.
    ///
    /// Pops the queue until it finds a key still pending and not already active.
    /// When `max_active` tasks are already active the queue is left untouched.
    pub fn claim_next_with_limit(&self, max_active: u32) -> Option<ContentRevisionSyncKey> {
        let mut state = self.lock();
        claim_next_locked(&mut state, max_active)
    }

    /// FFI-shaped claim using [`CONTENT_REVISION_SYNC_CONCURRENCY`].
    ///
    /// Returns the claimed key JSON, or `None` when nothing is claimable.
    pub fn claim_next(&self) -> Option<String> {
        self.claim_next_with_limit(CONTENT_REVISION_SYNC_CONCURRENCY)
            .map(|key| key.to_json())
    }

    /// JSON form of [`Self::claim_next_with_limit`]:
    /// `{"job": key|null, "activeCount", "orderCount", "pendingCount"}`.
    pub fn claim_next_json(&self, max_active: u32) -> String {
        let mut state = self.lock();
        let job = claim_next_locked(&mut state, max_active);
        let mut object = ObjectBuilder::new();
        object.field(
            "job",
            job.as_ref()
                .map(ContentRevisionSyncKey::to_value)
                .unwrap_or(JsonValue::Null),
        );
        object.field("activeCount", json_len(state.active.len()));
        object.field("orderCount", json_len(state.order.len()));
        object.field("pendingCount", json_len(state.pending.len()));
        object.finish().to_json()
    }

    /// FFI-shaped aggregate finish: release one claimed job and apply its
    /// outcome in one transition.
    ///
    /// `job_json` is the key JSON returned by [`Self::claim_next`];
    /// `outcome_json` is `{"kind":"proven"|"retry"|"discard", "rowValid": bool}`.
    /// `proven` removes a still-pending key and publishes a completion only
    /// when `rowValid` is true and the key's directory is still adopted;
    /// `retry` keeps pending as it was; `discard` removes the pending key.
    /// All three release the active key. The result carries `action`,
    /// `released`, `pendingRemoved`, `published`, `completion`, counts and
    /// `draining`.
    pub fn finish(&self, job_json: &str, outcome_json: &str) -> Result<String, StoreError> {
        let key = ContentRevisionSyncKey::from_json(job_json)?;
        let root = parse_root(outcome_json)?;
        let map = expect_object(&root, "finish")?;
        let kind = req_str(map, "kind")?;
        let row_valid = match kind.as_str() {
            "proven" => Some(req_bool(map, "rowValid")?),
            "retry" | "discard" => {
                let _ = opt_bool(map, "rowValid")?;
                None
            }
            _ => return Err(StoreError::Field("kind")),
        };
        let mut state = self.lock();
        let mut pending_removed = false;
        let mut completion = None;
        let action = match kind.as_str() {
            "proven" => {
                if state.pending.contains(&key) {
                    state.pending.remove(&key);
                    pending_removed = true;
                    completion = publish_completion(&mut state, &key, row_valid.unwrap_or(false));
                    "completed"
                } else {
                    "keep"
                }
            }
            "retry" => "retry",
            "discard" => {
                pending_removed = state.pending.remove(&key);
                "discard"
            }
            _ => unreachable!("kind validated above"),
        };
        let released = state.active.remove(&key);
        let mut object = ObjectBuilder::new();
        object.field("action", json_str(action));
        object.field("released", json_bool(released));
        object.field("pendingRemoved", json_bool(pending_removed));
        object.field("published", json_bool(completion.is_some()));
        object.field(
            "completion",
            completion
                .as_ref()
                .map(ContentRevisionCompletion::to_value)
                .unwrap_or(JsonValue::Null),
        );
        object.field("pendingCount", json_len(state.pending.len()));
        object.field("orderCount", json_len(state.order.len()));
        object.field("activeCount", json_len(state.active.len()));
        object.field("draining", json_bool(state.draining));
        Ok(object.finish().to_json())
    }

    // -----------------------------------------------------------------------
    // Job lifecycle around async cache/network work
    // -----------------------------------------------------------------------

    /// First synchronous guard of `runContentRevisionSync`.
    ///
    /// Request: `{"key": <key>, "rowValid": bool, "cacheAvailable": bool}`.
    /// When the key is not pending, the row is not valid, or the cache object
    /// is missing, the pending key is dropped. Otherwise the caller loads the
    /// cached body. Response action: `"load"` or `"drop"`.
    pub fn begin_job_json(&self, request_json: &str) -> Result<String, StoreError> {
        let root = parse_root(request_json)?;
        let map = expect_object(&root, "beginJob")?;
        let key = key_from_field(map, "key")?;
        let row_valid = req_bool(map, "rowValid")?;
        let cache_available = req_bool(map, "cacheAvailable")?;
        let mut state = self.lock();
        let pending_contains = state.pending.contains(&key);
        if !pending_contains || !row_valid || !cache_available {
            if pending_contains {
                state.pending.remove(&key);
            }
            return Ok(job_action_outcome("drop", pending_contains, None, &state).to_json());
        }
        Ok(job_action_outcome("load", false, None, &state).to_json())
    }

    /// Decision after `cache.load(sessionId:)` returns.
    ///
    /// Request: `{"key": <key>, "cachedAvailable": bool, "rowValid": bool,
    /// "cachedHasBody": bool, "cachedRevision": string|null?}`. When
    /// `cachedAvailable` is false only that field is needed.
    ///
    /// Mirrors the Swift guard order:
    /// 1. no cached body -> keep the token queued (`"keep"`);
    /// 2. pending cleared or row no longer valid -> drop pending (`"drop"`);
    /// 3. empty body (`items.isEmpty && throughSeq == nil`) -> `"keep"`;
    /// 4. cached revision already equals the exact key revision -> remove
    ///    pending proof path (`"completed"`, publishing a completion);
    /// 5. otherwise stage the body (`"stage"`).
    pub fn after_load_json(&self, request_json: &str) -> Result<String, StoreError> {
        let root = parse_root(request_json)?;
        let map = expect_object(&root, "afterLoad")?;
        let key = key_from_field(map, "key")?;
        let cached_available = req_bool(map, "cachedAvailable")?;
        if !cached_available {
            let state = self.lock();
            return Ok(job_action_outcome("keep", false, None, &state).to_json());
        }
        let row_valid = req_bool(map, "rowValid")?;
        let cached_has_body = req_bool(map, "cachedHasBody")?;
        let cached_revision = opt_str(map, "cachedRevision")?;
        let mut state = self.lock();
        let pending_contains = state.pending.contains(&key);
        if !pending_contains || !row_valid {
            if pending_contains {
                state.pending.remove(&key);
            }
            return Ok(job_action_outcome("drop", pending_contains, None, &state).to_json());
        }
        if !cached_has_body {
            return Ok(job_action_outcome("keep", false, None, &state).to_json());
        }
        if cached_revision.as_deref() == Some(key.revision.as_str()) {
            let removed = state.pending.remove(&key);
            let completion = publish_completion(&mut state, &key, row_valid);
            return Ok(
                job_action_outcome("completed", removed, completion.as_ref(), &state).to_json(),
            );
        }
        Ok(job_action_outcome("stage", false, None, &state).to_json())
    }

    /// Decision after the staged replacement returns.
    ///
    /// Request: `{"key": <key>, "persistedAvailable": bool,
    /// "persistedRevision": string|null?, "rowValid": bool}`.
    ///
    /// Only the body read back from disk can prove the step: pending must still
    /// contain the key, the body must exist and its revision must equal the key
    /// revision exactly. On success pending is removed and a completion is
    /// published only if the directory is still adopted and `rowValid` is true.
    /// Response action: `"keep"` or `"completed"`.
    pub fn after_stage_json(&self, request_json: &str) -> Result<String, StoreError> {
        let root = parse_root(request_json)?;
        let map = expect_object(&root, "afterStage")?;
        let key = key_from_field(map, "key")?;
        let persisted_available = req_bool(map, "persistedAvailable")?;
        let persisted_revision = opt_str(map, "persistedRevision")?;
        let row_valid = req_bool(map, "rowValid")?;
        let mut state = self.lock();
        let pending_contains = state.pending.contains(&key);
        let matches =
            persisted_available && persisted_revision.as_deref() == Some(key.revision.as_str());
        if !pending_contains || !matches {
            return Ok(job_action_outcome("keep", false, None, &state).to_json());
        }
        let removed = state.pending.remove(&key);
        let completion = publish_completion(&mut state, &key, row_valid);
        Ok(job_action_outcome("completed", removed, completion.as_ref(), &state).to_json())
    }

    /// `defer { activeContentRevisionSyncs.remove(key) }` for one claimed job.
    ///
    /// `key_json` is a key object. Response:
    /// `{"released", "activeCount", "pendingCount", "orderCount", "draining"}`.
    /// Releasing a key that is no longer active is a no-op.
    pub fn finish_job_json(&self, key_json: &str) -> Result<String, StoreError> {
        let key = ContentRevisionSyncKey::from_json(key_json)?;
        let mut state = self.lock();
        let released = state.active.remove(&key);
        let mut object = ObjectBuilder::new();
        object.field("released", json_bool(released));
        object.field("activeCount", json_len(state.active.len()));
        object.field("pendingCount", json_len(state.pending.len()));
        object.field("orderCount", json_len(state.order.len()));
        object.field("draining", json_bool(state.draining));
        Ok(object.finish().to_json())
    }

    // -----------------------------------------------------------------------
    // Completion lookups
    // -----------------------------------------------------------------------

    /// `AppModel.contentRevisionCompletion(for:)`.
    ///
    /// `directory_current` is the shell's `sessionDirectoryIdentity(for:) ==
    /// directory` check; false answers nil from another scope without clearing
    /// the proof.
    pub fn completion_proof(
        &self,
        session_id: &str,
        directory_current: bool,
    ) -> Option<ContentRevisionCompletion> {
        if !directory_current {
            return None;
        }
        let state = self.lock();
        let directory = state.directory.as_ref()?;
        state
            .completions
            .get(&CompletionKey {
                directory: directory.clone(),
                session_id: session_id.to_string(),
            })
            .cloned()
    }

    /// FFI-shaped completion lookup: proof JSON `{"revision","sequence"}` or
    /// `None`.
    pub fn completion(&self, session_id: &str, directory_current: bool) -> Option<String> {
        self.completion_proof(session_id, directory_current)
            .map(|completion| completion.to_value().to_json())
    }

    /// The adopted directory identity as JSON, or `"null"` when none is adopted.
    pub fn directory_json(&self) -> String {
        let state = self.lock();
        encode_optional_directory(state.directory.as_ref()).to_json()
    }

    /// JSON form of [`Self::completion_proof`].
    ///
    /// Request: `{"sessionId": string, "directoryCurrent": bool}`.
    /// Response: `{"completion": {"revision": string, "sequence": number}|null}`.
    pub fn completion_json(&self, request_json: &str) -> Result<String, StoreError> {
        let root = parse_root(request_json)?;
        let map = expect_object(&root, "completion")?;
        let session_id = req_str(map, "sessionId")?;
        let directory_current = req_bool(map, "directoryCurrent")?;
        let completion = self.completion_proof(&session_id, directory_current);
        let mut object = ObjectBuilder::new();
        object.field(
            "completion",
            completion
                .as_ref()
                .map(ContentRevisionCompletion::to_value)
                .unwrap_or(JsonValue::Null),
        );
        Ok(object.finish().to_json())
    }

    /// Complete completion state for the adopted directory.
    ///
    /// Response: `{"directory": identity|null, "sequence": number,
    /// "completionCount": number, "completions": [{"directory", "sessionId",
    /// "revision", "sequence"}]}`.
    pub fn completion_snapshot_json(&self) -> String {
        let state = self.lock();
        let mut object = ObjectBuilder::new();
        object.field(
            "directory",
            encode_optional_directory(state.directory.as_ref()),
        );
        object.field("sequence", json_uint(state.completion_sequence));
        object.field("completionCount", json_len(state.completions.len()));
        object.field("completions", encode_completions(&state));
        object.finish().to_json()
    }

    // -----------------------------------------------------------------------
    // Invalidation and snapshots
    // -----------------------------------------------------------------------

    /// Adopt a new directory identity, or clear the adopted one when the
    /// request carries no directory / `"directory": null`.
    ///
    /// A change to a different identity, or clearing, drops observations,
    /// pending/order jobs and completions, matching the directory-switch branch
    /// of `scheduleContentRevisionSyncs`. Active keys and the monotonic
    /// completion sequence are preserved. Passing the currently adopted
    /// identity is a no-op.
    ///
    /// Response: `{"changed", "cleared", "directory", "clearedObserved",
    /// "clearedPending", "clearedOrder", "clearedCompletions", "observedCount",
    /// "pendingCount", "orderCount", "activeCount", "completionCount",
    /// "sequence"}`.
    pub fn invalidate_json(&self, request_json: &str) -> Result<String, StoreError> {
        let root = parse_root(request_json)?;
        let desired = match &root {
            JsonValue::Null => None,
            JsonValue::Object(map) => match map.get("directory") {
                None | Some(JsonValue::Null) => None,
                Some(value) => Some(SessionDirectoryIdentity::from_value(value)?),
            },
            _ => return Err(StoreError::Field("invalidate")),
        };
        let mut state = self.lock();
        let changed = state.directory != desired;
        let had_scoped_state = !state.observed.is_empty()
            || !state.pending.is_empty()
            || !state.order.is_empty()
            || !state.completions.is_empty();
        let should_clear = changed || (desired.is_none() && had_scoped_state);
        let counts = if should_clear {
            state.clear_scoped()
        } else {
            ClearedCounts::default()
        };
        state.directory = desired;
        let mut object = ObjectBuilder::new();
        object.field("changed", json_bool(changed));
        object.field("cleared", json_bool(should_clear));
        object.field(
            "directory",
            encode_optional_directory(state.directory.as_ref()),
        );
        object.field("clearedObserved", json_len(counts.observed));
        object.field("clearedPending", json_len(counts.pending));
        object.field("clearedOrder", json_len(counts.order));
        object.field("clearedCompletions", json_len(counts.completions));
        object.field("observedCount", json_len(state.observed.len()));
        object.field("pendingCount", json_len(state.pending.len()));
        object.field("orderCount", json_len(state.order.len()));
        object.field("activeCount", json_len(state.active.len()));
        object.field("completionCount", json_len(state.completions.len()));
        object.field("sequence", json_uint(state.completion_sequence));
        Ok(object.finish().to_json())
    }

    /// FFI-shaped full invalidation: forget the directory, observations,
    /// pending/order queues, active leases and completions, while retaining
    /// the monotonic completion sequence. Returns the new snapshot JSON.
    pub fn invalidate(&self) -> String {
        let mut state = self.lock();
        state.directory = None;
        state.clear_scoped();
        state.active.clear();
        state.draining = false;
        drop(state);
        self.snapshot_json()
    }

    /// Alias for [`Self::invalidate`], returning the new snapshot JSON.
    pub fn clear(&self) -> String {
        self.invalidate()
    }

    /// Full in-memory snapshot for diagnostics and tests.
    ///
    /// Response: `{"directory", "observed": {sessionId: token}, "pending",
    /// "order", "active", "completions", "completionCount", "sequence",
    /// "draining"}`.
    pub fn snapshot(&self) -> String {
        self.snapshot_json()
    }

    /// Full in-memory snapshot for diagnostics and tests.
    ///
    /// Response: `{"directory", "observed": {sessionId: token}, "pending",
    /// "order", "active", "completions", "completionCount", "sequence",
    /// "draining"}`.
    pub fn snapshot_json(&self) -> String {
        let state = self.lock();
        let mut object = ObjectBuilder::new();
        object.field(
            "directory",
            encode_optional_directory(state.directory.as_ref()),
        );
        let observed: BTreeMap<String, JsonValue> = state
            .observed
            .iter()
            .map(|(session_id, revision)| (session_id.clone(), json_str(revision)))
            .collect();
        object.field("observed", JsonValue::Object(observed));
        object.field(
            "pending",
            JsonValue::Array(
                state
                    .pending
                    .iter()
                    .map(ContentRevisionSyncKey::to_value)
                    .collect(),
            ),
        );
        object.field(
            "order",
            JsonValue::Array(
                state
                    .order
                    .iter()
                    .map(ContentRevisionSyncKey::to_value)
                    .collect(),
            ),
        );
        object.field(
            "active",
            JsonValue::Array(
                state
                    .active
                    .iter()
                    .map(ContentRevisionSyncKey::to_value)
                    .collect(),
            ),
        );
        object.field("completions", encode_completions(&state));
        object.field("completionCount", json_len(state.completions.len()));
        object.field("sequence", json_uint(state.completion_sequence));
        object.field("draining", json_bool(state.draining));
        object.finish().to_json()
    }
}

fn claim_next_locked(state: &mut State, max_active: u32) -> Option<ContentRevisionSyncKey> {
    let max_active = usize::try_from(max_active).unwrap_or(usize::MAX);
    if state.active.len() >= max_active {
        return None;
    }
    while let Some(key) = state.order.pop_front() {
        if state.pending.contains(&key) && !state.active.contains(&key) {
            state.active.insert(key.clone());
            return Some(key);
        }
    }
    None
}

/// `publishContentRevisionCompletion(for:)`.
fn publish_completion(
    state: &mut State,
    key: &ContentRevisionSyncKey,
    row_valid: bool,
) -> Option<ContentRevisionCompletion> {
    if state.directory.as_ref() != Some(&key.directory) || !row_valid {
        return None;
    }
    state.completion_sequence = state.completion_sequence.wrapping_add(1);
    let completion = ContentRevisionCompletion {
        revision: key.revision.clone(),
        sequence: state.completion_sequence,
    };
    state.completions.insert(
        CompletionKey {
            directory: key.directory.clone(),
            session_id: key.session_id.clone(),
        },
        completion.clone(),
    );
    Some(completion)
}

fn key_from_field(
    map: &BTreeMap<String, JsonValue>,
    field: &'static str,
) -> Result<ContentRevisionSyncKey, StoreError> {
    let value = map.get(field).ok_or(StoreError::Field(field))?;
    ContentRevisionSyncKey::from_value(value)
}

fn job_action_outcome(
    action: &str,
    pending_removed: bool,
    completion: Option<&ContentRevisionCompletion>,
    state: &State,
) -> JsonValue {
    let mut object = ObjectBuilder::new();
    object.field("action", json_str(action));
    object.field("pendingRemoved", json_bool(pending_removed));
    object.field("published", json_bool(completion.is_some()));
    object.field(
        "completion",
        completion
            .map(ContentRevisionCompletion::to_value)
            .unwrap_or(JsonValue::Null),
    );
    object.field("pendingCount", json_len(state.pending.len()));
    object.field("orderCount", json_len(state.order.len()));
    object.field("activeCount", json_len(state.active.len()));
    object.finish()
}

fn encode_key_slice(keys: &[ContentRevisionSyncKey]) -> JsonValue {
    JsonValue::Array(keys.iter().map(ContentRevisionSyncKey::to_value).collect())
}

fn encode_optional_directory(directory: Option<&SessionDirectoryIdentity>) -> JsonValue {
    directory
        .map(SessionDirectoryIdentity::to_value)
        .unwrap_or(JsonValue::Null)
}

fn encode_completions(state: &State) -> JsonValue {
    JsonValue::Array(
        state
            .completions
            .iter()
            .map(|(key, completion)| {
                let mut object = ObjectBuilder::new();
                object.field("directory", key.directory.to_value());
                object.field("sessionId", json_str(&key.session_id));
                object.field("revision", json_str(&completion.revision));
                object.field("sequence", json_uint(completion.sequence));
                object.finish()
            })
            .collect(),
    )
}

fn json_len(value: usize) -> JsonValue {
    json_i64(i64::try_from(value).unwrap_or(i64::MAX))
}

/// JSON has no unsigned integer in `mizar-protocol`'s value type; values that
/// fit `i64` are written as digits and larger ones (unreachable for practical
/// sequences) fall back to a decimal string.
fn json_uint(value: u64) -> JsonValue {
    match i64::try_from(value) {
        Ok(value) => JsonValue::Integer(value),
        Err(_) => JsonValue::String(value.to_string()),
    }
}

fn uint_value(value: &JsonValue, key: &'static str) -> Result<u64, StoreError> {
    match value {
        JsonValue::Integer(value) => u64::try_from(*value).map_err(|_| StoreError::Number(key)),
        JsonValue::Number(value) => JsonValue::Number(*value)
            .as_i64()
            .and_then(|integer| u64::try_from(integer).ok())
            .ok_or(StoreError::Number(key)),
        JsonValue::String(text) => text.parse::<u64>().map_err(|_| StoreError::Number(key)),
        _ => Err(StoreError::Field(key)),
    }
}

fn opt_uint(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<u64>, StoreError> {
    match map.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(value) => uint_value(value, key).map(Some),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mizar_protocol::parse_json;
    use serde_json::{json, Value};

    fn parse(text: &str) -> Value {
        serde_json::from_str(text).expect("valid JSON response")
    }

    fn dir(host: &str) -> Value {
        json!({
            "hostId": host,
            "engine": "dsh",
            "serverMode": "official",
            "origin": "https://relay.example",
            "accountId": "acct-a",
            "selectionGeneration": 1,
            "directoryGeneration": 2,
        })
    }

    fn row(session_id: &str, revision: Option<&str>) -> Value {
        json!({
            "sessionId": session_id,
            "origin": "user",
            "contentRevision": revision,
        })
    }

    fn subagent_row(session_id: &str, revision: &str) -> Value {
        json!({
            "sessionId": session_id,
            "origin": "subagent",
            "contentRevision": revision,
        })
    }

    fn key(directory: &Value, session_id: &str, revision: &str) -> Value {
        json!({
            "directory": directory,
            "sessionId": session_id,
            "revision": revision,
        })
    }

    fn schedule(core: &ContentRevisionSyncCore, directory: &Value, rows: &[Value]) -> Value {
        let request = json!({"directory": directory, "activeRows": rows});
        parse(&core.schedule_json(&request.to_string()).expect("schedule"))
    }

    fn claim(core: &ContentRevisionSyncCore, max_active: u32) -> Value {
        parse(&core.claim_next_json(max_active))
    }

    fn begin(
        core: &ContentRevisionSyncCore,
        key: &Value,
        row_valid: bool,
        cache_available: bool,
    ) -> Value {
        let request = json!({
            "key": key,
            "rowValid": row_valid,
            "cacheAvailable": cache_available,
        });
        parse(
            &core
                .begin_job_json(&request.to_string())
                .expect("begin job"),
        )
    }

    fn after_load(
        core: &ContentRevisionSyncCore,
        key: &Value,
        row_valid: bool,
        cached_available: bool,
        cached_has_body: bool,
        cached_revision: Option<&str>,
    ) -> Value {
        let request = json!({
            "key": key,
            "rowValid": row_valid,
            "cachedAvailable": cached_available,
            "cachedHasBody": cached_has_body,
            "cachedRevision": cached_revision,
        });
        parse(
            &core
                .after_load_json(&request.to_string())
                .expect("after load"),
        )
    }

    fn after_stage(
        core: &ContentRevisionSyncCore,
        key: &Value,
        row_valid: bool,
        persisted_available: bool,
        persisted_revision: Option<&str>,
    ) -> Value {
        let request = json!({
            "key": key,
            "rowValid": row_valid,
            "persistedAvailable": persisted_available,
            "persistedRevision": persisted_revision,
        });
        parse(
            &core
                .after_stage_json(&request.to_string())
                .expect("after stage"),
        )
    }

    fn finish(core: &ContentRevisionSyncCore, key: &Value) -> Value {
        parse(&core.finish_job_json(&key.to_string()).expect("finish job"))
    }

    fn completion(core: &ContentRevisionSyncCore, session_id: &str, current: bool) -> Value {
        let request = json!({
            "sessionId": session_id,
            "directoryCurrent": current,
        });
        parse(
            &core
                .completion_json(&request.to_string())
                .expect("completion"),
        )
    }

    fn completion_snapshot(core: &ContentRevisionSyncCore) -> Value {
        parse(&core.completion_snapshot_json())
    }

    fn snapshot(core: &ContentRevisionSyncCore) -> Value {
        parse(&core.snapshot_json())
    }

    fn invalidate(core: &ContentRevisionSyncCore, request: &Value) -> Value {
        parse(
            &core
                .invalidate_json(&request.to_string())
                .expect("invalidate"),
        )
    }

    fn scheduled_job(
        core: &ContentRevisionSyncCore,
        directory: &Value,
        session: &str,
        rev: &str,
    ) -> Value {
        let outcome = schedule(core, directory, &[row(session, Some(rev))]);
        assert_eq!(outcome["discovered"].as_array().map(Vec::len), Some(1));
        let claimed = claim(core, CONTENT_REVISION_SYNC_CONCURRENCY);
        claimed["job"].clone()
    }

    #[test]
    fn verified_and_literal_tokens_trim_only_for_emptiness() {
        assert_eq!(verified_content_revision(None), None);
        assert_eq!(verified_content_revision(Some("")), None);
        assert_eq!(
            verified_content_revision(Some(" \t\r\n\u{3000}\u{00a0}\u{200b}")),
            None
        );
        assert_eq!(
            verified_content_revision(Some("  rev-a \n\u{200b}")),
            Some("rev-a".to_string())
        );
        assert_eq!(
            verified_content_revision(Some("rev a")),
            Some("rev a".to_string())
        );

        assert_eq!(literal_revision(None), None);
        assert_eq!(literal_revision(Some("")), None);
        assert_eq!(literal_revision(Some(" \n\u{3000}\u{200b}")), None);
        assert_eq!(
            literal_revision(Some(" rev-a ")),
            Some(" rev-a ".to_string())
        );
        assert_eq!(literal_revision(Some("rev a")), Some("rev a".to_string()));
    }

    #[test]
    fn page_verdict_matches_swift_admission_rules() {
        use PageRevisionVerdict::{Fresh, Refused, Unknown};

        // No proven stored token: legacy fresh-wins admission.
        assert_eq!(page_verdict(Some("anything"), None, None), Fresh);
        assert_eq!(
            page_verdict(Some("anything"), Some("   "), Some("old")),
            Fresh
        );
        assert_eq!(page_verdict(None, Some("\u{200b}"), None), Fresh);

        // Same token wins even when the request started under an older token.
        assert_eq!(
            page_verdict(Some("rev-b"), Some("rev-b"), Some("rev-a")),
            Fresh
        );
        // A stale explicit page is refused even under its own old baseline.
        assert_eq!(
            page_verdict(Some("rev-a"), Some("rev-b"), Some("rev-a")),
            Refused
        );

        // Nil/whitespace echo is admitted only while the baseline is still stored.
        assert_eq!(page_verdict(None, Some("rev-b"), Some("rev-b")), Unknown);
        assert_eq!(
            page_verdict(Some(" \n"), Some("rev-b"), Some("rev-b")),
            Unknown
        );
        assert_eq!(page_verdict(None, Some("rev-b"), Some("rev-a")), Refused);
        assert_eq!(page_verdict(None, Some("rev-b"), None), Refused);
        assert_eq!(
            page_verdict(Some("  "), Some("rev-b"), Some("   ")),
            Refused
        );

        // Matching is literal: surrounding spaces and case are not folded.
        assert_eq!(
            page_verdict(Some(" rev-b "), Some("rev-b"), Some("rev-b")),
            Refused
        );
        assert_eq!(page_verdict(Some(" rev-b "), Some(" rev-b "), None), Fresh);
        assert_eq!(
            page_verdict(Some("REV-B"), Some("rev-b"), Some("rev-b")),
            Refused
        );
        assert_eq!(page_verdict(None, Some("rev-b"), Some(" rev-b ")), Refused);
        assert_eq!(
            page_verdict(None, Some(" rev-b "), Some(" rev-b ")),
            Unknown
        );

        assert!(Fresh.accepts());
        assert!(!Fresh.preserves_known_items());
        assert!(Unknown.accepts());
        assert!(Unknown.preserves_known_items());
        assert!(!Refused.accepts());
        assert!(!Refused.preserves_known_items());
    }

    #[test]
    fn page_verdict_json_reports_merge_shape() {
        let core = ContentRevisionSyncCore::new();

        let fresh = parse(
            &core
                .page_verdict_json(
                    r#"{"pageRevision":"rev-b","knownRevision":"rev-b","baselineRevision":"rev-a"}"#,
                )
                .unwrap(),
        );
        assert_eq!(fresh["verdict"], "fresh");
        assert_eq!(fresh["accepted"], true);
        assert_eq!(fresh["preserveKnownItems"], false);

        // Missing pageRevision is a nil echo.
        let unknown = parse(
            &core
                .page_verdict_json(r#"{"knownRevision":"rev-b","baselineRevision":"rev-b"}"#)
                .unwrap(),
        );
        assert_eq!(unknown["verdict"], "unknown");
        assert_eq!(unknown["accepted"], true);
        assert_eq!(unknown["preserveKnownItems"], true);

        let refused = parse(
            &core
                .page_verdict_json(
                    r#"{"pageRevision":"rev-a","knownRevision":"rev-b","baselineRevision":"rev-a"}"#,
                )
                .unwrap(),
        );
        assert_eq!(refused["verdict"], "refused");
        assert_eq!(refused["accepted"], false);
        assert_eq!(refused["preserveKnownItems"], false);

        assert!(core.page_verdict_json("[]").is_err());
        assert!(core.page_verdict_json(r#"{"knownRevision":42}"#).is_err());
    }

    #[test]
    fn unknown_echo_admission_keeps_cached_items_and_appends_unknown_ids() {
        assert_eq!(
            page_verdict(None, Some("rev-b"), Some("rev-b")),
            PageRevisionVerdict::Unknown
        );
        let cached = json!([{
            "id": "seq-1",
            "kind": "user",
            "text": "corrected",
            "at": 1,
        }]);
        let fresh = json!([
            {"id": "seq-1", "kind": "user", "text": "echoed", "at": 1},
            {"id": "seq-2", "kind": "user", "text": "new", "at": 2},
        ]);
        let merged = crate::merge_unknown_echo_json(&cached.to_string(), &fresh.to_string())
            .expect("merge unknown echo");
        let items = parse(&merged);
        let by_id: BTreeMap<&str, &str> = items
            .as_array()
            .unwrap()
            .iter()
            .map(|item| (item["id"].as_str().unwrap(), item["text"].as_str().unwrap()))
            .collect();
        assert_eq!(by_id.get("seq-1"), Some(&"corrected"));
        assert_eq!(by_id.get("seq-2"), Some(&"new"));
    }

    #[test]
    fn source_revision_match_uses_verified_tokens_then_updated_at() {
        assert!(source_revisions_match(
            Some(" rev-1 "),
            Some("rev-1"),
            10.0,
            20.0
        ));
        assert!(!source_revisions_match(
            Some("rev-1"),
            Some("rev-2"),
            10.0,
            10.0
        ));
        assert!(source_revisions_match(None, Some("  "), 42.0, 42.0));
        assert!(!source_revisions_match(None, Some("  "), 42.0, 43.0));
        assert!(!source_revisions_match(Some("rev-1"), None, 42.0, 42.0));
        assert!(!source_revisions_match(None, Some("rev-1"), 42.0, 42.0));
    }

    #[test]
    fn schedule_first_observation_enqueues_and_dedups() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");
        let rows = vec![
            row("s1", Some(" rev-a ")),
            row("s2", Some("  ")),
            row("s3", Some("rev-c")),
            subagent_row("s4", "rev-d"),
            json!({"sessionId": "s5", "isSubagent": true, "contentRevision": "rev-e"}),
        ];

        let outcome = schedule(&core, &d, &rows);
        assert_eq!(outcome["directoryChanged"], true);
        assert_eq!(outcome["firstObservation"], true);
        assert_eq!(
            outcome["discovered"],
            json!([key(&d, "s1", "rev-a"), key(&d, "s3", "rev-c")])
        );
        assert_eq!(outcome["retried"], json!([]));
        assert_eq!(outcome["pendingCount"], 2);
        assert_eq!(outcome["orderCount"], 2);
        assert_eq!(outcome["activeCount"], 0);
        assert_eq!(outcome["completionCount"], 0);
        assert_eq!(outcome["draining"], false);
        assert_eq!(outcome["shouldStartDrain"], true);

        let state = snapshot(&core);
        assert_eq!(state["observed"], json!({"s1": "rev-a", "s3": "rev-c"}));
        assert_eq!(
            state["pending"],
            json!([key(&d, "s1", "rev-a"), key(&d, "s3", "rev-c")])
        );
        assert_eq!(
            state["order"],
            json!([key(&d, "s1", "rev-a"), key(&d, "s3", "rev-c")])
        );

        // Same directory/tokens: nothing is discovered or re-queued.
        let again = schedule(&core, &d, &rows);
        assert_eq!(again["directoryChanged"], false);
        assert_eq!(again["firstObservation"], false);
        assert_eq!(again["discovered"], json!([]));
        assert_eq!(again["retried"], json!([]));
        assert_eq!(again["pendingCount"], 2);
        assert_eq!(again["orderCount"], 2);
    }

    #[test]
    fn schedule_dedups_duplicate_rows_and_queues_changed_tokens_separately() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");

        // First observation is true for every row of the call; pending-set
        // insertion is what dedups a repeated session/rev pair.
        let first = schedule(
            &core,
            &d,
            &[
                row("s1", Some("rev-a")),
                row("s1", Some("rev-a")),
                row("s1", Some("rev-b")),
            ],
        );
        assert_eq!(first["firstObservation"], true);
        assert_eq!(
            first["discovered"],
            json!([key(&d, "s1", "rev-a"), key(&d, "s1", "rev-b"),])
        );
        assert_eq!(first["pendingCount"], 2);
        assert_eq!(first["orderCount"], 2);
        assert_eq!(first["shouldStartDrain"], true);
        assert_eq!(snapshot(&core)["observed"], json!({"s1": "rev-b"}));

        // A same-directory schedule with no token change discovers nothing.
        let second = schedule(&core, &d, &[row("s1", Some("rev-b"))]);
        assert_eq!(second["discovered"], json!([]));
        assert_eq!(second["retried"], json!([]));
    }

    #[test]
    fn retry_pass_requeues_pending_sorted_and_never_duplicates_order() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");
        let rows = vec![
            row("s2", Some("rev-b")),
            row("s1", Some("rev-z")),
            row("s1", Some("rev-a")),
            row("s3", Some("rev-c")),
        ];
        let first = schedule(&core, &d, &rows);
        assert_eq!(first["pendingCount"], 4);
        assert_eq!(first["orderCount"], 4);

        // Claim all four and release them without proving anything; the keys
        // stay pending and the order queue becomes empty.
        let discovered = first["discovered"].as_array().unwrap().clone();
        for expected in &discovered {
            let claimed = claim(&core, 4);
            assert_eq!(&claimed["job"], expected);
        }
        assert!(claim(&core, 4)["job"].is_null());
        for expected in &discovered {
            let released = finish(&core, expected);
            assert_eq!(released["released"], true);
        }
        let state = snapshot(&core);
        assert_eq!(state["pending"].as_array().unwrap().len(), 4);
        assert_eq!(state["order"].as_array().unwrap().len(), 0);
        assert_eq!(state["active"].as_array().unwrap().len(), 0);

        // Same scope refresh retries pending keys in (sessionId, revision) order.
        let retry = schedule(&core, &d, &rows);
        assert_eq!(retry["discovered"], json!([]));
        assert_eq!(
            retry["retried"],
            json!([
                key(&d, "s1", "rev-a"),
                key(&d, "s1", "rev-z"),
                key(&d, "s2", "rev-b"),
                key(&d, "s3", "rev-c"),
            ])
        );
        assert_eq!(retry["orderCount"], 4);
        assert_eq!(retry["pendingCount"], 4);

        // Already queued entries are not appended again.
        let queued = schedule(&core, &d, &rows);
        assert_eq!(queued["retried"], json!([]));
        assert_eq!(queued["orderCount"], 4);
        assert_eq!(
            snapshot(&core)["order"],
            json!([
                key(&d, "s1", "rev-a"),
                key(&d, "s1", "rev-z"),
                key(&d, "s2", "rev-b"),
                key(&d, "s3", "rev-c"),
            ])
        );
    }

    #[test]
    fn schedule_active_key_is_not_re_enqueued_but_new_token_is() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");
        let rows = vec![row("s1", Some("rev-a")), row("s2", Some("rev-b"))];
        schedule(&core, &d, &rows);
        let job = claim(&core, CONTENT_REVISION_SYNC_CONCURRENCY);
        assert_eq!(job["job"], key(&d, "s1", "rev-a"));
        assert_eq!(job["activeCount"], 1);

        // Retry pass skips active s1/rev-a and already-queued s2/rev-b.
        let same = schedule(&core, &d, &rows);
        assert_eq!(same["discovered"], json!([]));
        assert_eq!(same["retried"], json!([]));
        assert_eq!(same["orderCount"], 1);

        // Token change while the old task is still active queues the new key.
        let changed = schedule(
            &core,
            &d,
            &[row("s1", Some("rev-b")), row("s2", Some("rev-b"))],
        );
        assert_eq!(changed["discovered"], json!([key(&d, "s1", "rev-b")]));
        assert_eq!(changed["pendingCount"], 3);
        assert_eq!(changed["orderCount"], 2);
        assert_eq!(changed["activeCount"], 1);
    }

    #[test]
    fn schedule_prunes_observed_tokens_for_removed_blank_or_subagent_rows() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");
        schedule(
            &core,
            &d,
            &[
                row("s1", Some("rev-a")),
                row("s2", Some("rev-b")),
                row("s3", Some("rev-c")),
            ],
        );
        assert_eq!(
            snapshot(&core)["observed"],
            json!({"s1": "rev-a", "s2": "rev-b", "s3": "rev-c"})
        );

        let pruned = schedule(
            &core,
            &d,
            &[
                row("s1", Some("rev-a")),
                row("s2", None),
                subagent_row("s3", "rev-c"),
            ],
        );
        assert_eq!(pruned["discovered"], json!([]));
        assert_eq!(snapshot(&core)["observed"], json!({"s1": "rev-a"}));

        // Reappearing with a new token is a fresh observation.
        let reappeared = schedule(
            &core,
            &d,
            &[
                row("s1", Some("rev-a")),
                row("s2", None),
                row("s3", Some("rev-d")),
            ],
        );
        assert_eq!(reappeared["discovered"], json!([key(&d, "s3", "rev-d")]));
        assert_eq!(
            snapshot(&core)["observed"],
            json!({"s1": "rev-a", "s3": "rev-d"})
        );

        // An empty observed map makes the next non-empty schedule a first
        // observation again, as in Swift's `previous.isEmpty` check.
        let fresh_core = ContentRevisionSyncCore::new();
        schedule(&fresh_core, &d, &[row("s1", Some("  "))]);
        let later = schedule(&fresh_core, &d, &[row("s1", Some("rev-x"))]);
        assert_eq!(later["firstObservation"], true);
        assert_eq!(later["discovered"], json!([key(&d, "s1", "rev-x")]));
    }

    #[test]
    fn directory_optional_fields_compare_equal_when_absent_or_null() {
        let core = ContentRevisionSyncCore::new();
        let d1 = json!({
            "hostId": "host-a",
            "engine": null,
            "serverMode": "local",
            "origin": "local",
            "accountId": null,
            "selectionGeneration": 1,
            "directoryGeneration": 2,
        });
        let d2 = json!({
            "hostId": "host-a",
            "serverMode": "local",
            "origin": "local",
            "selectionGeneration": 1,
            "directoryGeneration": 2,
        });
        let first = schedule(&core, &d1, &[row("s1", Some("rev-a"))]);
        assert_eq!(first["directoryChanged"], true);
        let second = schedule(&core, &d2, &[row("s1", Some("rev-a"))]);
        assert_eq!(second["directoryChanged"], false);
        assert_eq!(second["discovered"], json!([]));

        // Changing only a generation is a different directory.
        let bumped = json!({
            "hostId": "host-a",
            "serverMode": "local",
            "origin": "local",
            "selectionGeneration": 1,
            "directoryGeneration": 3,
        });
        let third = schedule(&core, &bumped, &[row("s1", Some("rev-a"))]);
        assert_eq!(third["directoryChanged"], true);
        assert_eq!(third["firstObservation"], true);
        assert_eq!(third["discovered"], json!([key(&bumped, "s1", "rev-a")]));
    }

    #[test]
    fn drain_gate_and_claim_limits_are_respected() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");
        let rows = vec![
            row("s1", Some("rev-1")),
            row("s2", Some("rev-2")),
            row("s3", Some("rev-3")),
            row("s4", Some("rev-4")),
        ];
        assert_eq!(schedule(&core, &d, &rows)["shouldStartDrain"], true);

        let started = parse(&core.start_drain_json());
        assert_eq!(started["started"], true);
        assert_eq!(parse(&core.start_drain_json())["started"], false);
        assert_eq!(snapshot(&core)["draining"], true);

        // The queue is untouched while the active limit is reached.
        let first = claim(&core, 3);
        let second = claim(&core, 3);
        let third = claim(&core, 3);
        assert_eq!(first["job"], key(&d, "s1", "rev-1"));
        assert_eq!(second["job"], key(&d, "s2", "rev-2"));
        assert_eq!(third["job"], key(&d, "s3", "rev-3"));
        let blocked = claim(&core, 3);
        assert!(blocked["job"].is_null());
        assert_eq!(blocked["activeCount"], 3);
        assert_eq!(blocked["orderCount"], 1);
        assert_eq!(blocked["pendingCount"], 4);

        // Finishing one job releases its slot and lets the fourth job claim.
        let released = finish(&core, &key(&d, "s1", "rev-1"));
        assert_eq!(released["released"], true);
        assert_eq!(released["activeCount"], 2);
        let again = finish(&core, &key(&d, "s1", "rev-1"));
        assert_eq!(again["released"], false);
        assert_eq!(again["activeCount"], 2);
        let fourth = claim(&core, 3);
        assert_eq!(fourth["job"], key(&d, "s4", "rev-4"));
        assert_eq!(fourth["activeCount"], 3);
        assert_eq!(fourth["orderCount"], 0);

        // A zero limit never claims.
        assert!(claim(&core, 0)["job"].is_null());

        // Release all; an answer arriving while draining marks restart needed.
        for session in ["s2", "s3", "s4"] {
            let revision = match session {
                "s2" => "rev-2",
                "s3" => "rev-3",
                _ => "rev-4",
            };
            assert_eq!(finish(&core, &key(&d, session, revision))["released"], true);
        }
        let scheduled_late = schedule(&core, &d, &[row("s5", Some("rev-5"))]);
        assert_eq!(scheduled_late["shouldStartDrain"], false);
        let drained = parse(&core.finish_drain_json());
        assert_eq!(drained["shouldRestart"], true);
        assert_eq!(parse(&core.start_drain_json())["started"], true);
        let final_finish = parse(&core.finish_drain_json());
        assert_eq!(final_finish["shouldRestart"], true); // s5 still queued
        assert_eq!(snapshot(&core)["draining"], false);
    }

    #[test]
    fn finish_drain_with_empty_order_reports_no_restart() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");
        schedule(&core, &d, &[row("s1", Some("rev-1"))]);
        assert_eq!(parse(&core.start_drain_json())["started"], true);
        let job = claim(&core, CONTENT_REVISION_SYNC_CONCURRENCY);
        let key = job["job"].clone();
        begin(&core, &key, true, true);
        after_load(&core, &key, true, true, true, Some("rev-1"));
        finish(&core, &key);
        assert_eq!(parse(&core.finish_drain_json())["shouldRestart"], false);
        assert_eq!(parse(&core.start_drain_json())["started"], false);
    }

    #[test]
    fn begin_job_guards_drop_pending_or_allow_load() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");

        let key_valid = scheduled_job(&core, &d, "s1", "rev-a");
        let dropped = begin(&core, &key_valid, false, true);
        assert_eq!(dropped["action"], "drop");
        assert_eq!(dropped["pendingRemoved"], true);
        assert_eq!(dropped["pendingCount"], 0);
        finish(&core, &key_valid);

        schedule(&core, &d, &[row("s2", Some("rev-b"))]);
        let key_cache = claim(&core, 3)["job"].clone();
        let dropped = begin(&core, &key_cache, true, false);
        assert_eq!(dropped["action"], "drop");
        assert_eq!(dropped["pendingRemoved"], true);
        finish(&core, &key_cache);

        schedule(&core, &d, &[row("s4", Some("rev-d"))]);
        let key_ok = claim(&core, 3)["job"].clone();
        assert_eq!(key_ok, key(&d, "s4", "rev-d"));
        let load = begin(&core, &key_ok, true, true);
        assert_eq!(load["action"], "load");
        assert_eq!(load["pendingRemoved"], false);
        assert_eq!(load["pendingCount"], 1);
        finish(&core, &key_ok);
        assert_eq!(snapshot(&core)["pending"].as_array().unwrap().len(), 1);

        // Unknown key has nothing to drop but still reports drop.
        let ghost = key(&d, "ghost", "rev-z");
        let ghost_begin = begin(&core, &ghost, true, true);
        assert_eq!(ghost_begin["action"], "drop");
        assert_eq!(ghost_begin["pendingRemoved"], false);
    }

    #[test]
    fn after_load_branches_follow_swift_guard_order() {
        let d = dir("host-a");

        // No cached body: keep pending without reading rowValid.
        let core_missing = ContentRevisionSyncCore::new();
        let key_missing = scheduled_job(&core_missing, &d, "s1", "rev-a");
        let keep = parse(
            &core_missing
                .after_load_json(&json!({"key": key_missing, "cachedAvailable": false}).to_string())
                .unwrap(),
        );
        assert_eq!(keep["action"], "keep");
        assert_eq!(keep["completion"], Value::Null);
        assert_eq!(keep["pendingCount"], 1);
        finish(&core_missing, &key_missing);

        // Pending drop when cached body exists but row became invalid.
        let core_invalid = ContentRevisionSyncCore::new();
        let key_invalid = scheduled_job(&core_invalid, &d, "s2", "rev-b");
        let dropped = after_load(
            &core_invalid,
            &key_invalid,
            false,
            true,
            true,
            Some("rev-b"),
        );
        assert_eq!(dropped["action"], "drop");
        assert_eq!(dropped["pendingRemoved"], true);
        assert_eq!(dropped["pendingCount"], 0);
        finish(&core_invalid, &key_invalid);

        // Empty body keeps pending.
        let core_empty = ContentRevisionSyncCore::new();
        let key_empty = scheduled_job(&core_empty, &d, "s3", "rev-c");
        let empty = after_load(&core_empty, &key_empty, true, true, false, Some("rev-c"));
        assert_eq!(empty["action"], "keep");
        assert_eq!(empty["pendingCount"], 1);
        finish(&core_empty, &key_empty);

        // A different / nil cached revision stages; literal comparison.
        let core_stage = ContentRevisionSyncCore::new();
        let key_stage = scheduled_job(&core_stage, &d, "s4", "rev-d");
        let stage_nil = after_load(&core_stage, &key_stage, true, true, true, None);
        assert_eq!(stage_nil["action"], "stage");
        let stage_spaced = after_load(&core_stage, &key_stage, true, true, true, Some(" rev-d "));
        assert_eq!(stage_spaced["action"], "stage");
        assert_eq!(stage_spaced["pendingCount"], 1);
        finish(&core_stage, &key_stage);

        // Exact cached revision proves the step immediately.
        let core_done = ContentRevisionSyncCore::new();
        let key_done = scheduled_job(&core_done, &d, "s5", "rev-e");
        let completed = after_load(&core_done, &key_done, true, true, true, Some("rev-e"));
        assert_eq!(completed["action"], "completed");
        assert_eq!(completed["pendingRemoved"], true);
        assert_eq!(completed["published"], true);
        assert_eq!(completed["completion"]["revision"], "rev-e");
        assert_eq!(completed["completion"]["sequence"], 1);
        assert_eq!(completed["pendingCount"], 0);
        finish(&core_done, &key_done);

        assert_eq!(
            completion(&core_done, "s5", true)["completion"],
            json!({"revision": "rev-e", "sequence": 1})
        );
    }

    #[test]
    fn after_stage_only_accepts_exact_persisted_revision_and_publishes_when_valid() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");

        let key = scheduled_job(&core, &d, "s1", "rev-a");
        assert_eq!(begin(&core, &key, true, true)["action"], "load");

        // Missing, nil, or different persisted tokens stay pending.
        for (available, rev) in [(false, Some("rev-a")), (true, None), (true, Some("rev-a "))] {
            let outcome = after_stage(&core, &key, true, available, rev);
            assert_eq!(outcome["action"], "keep");
            assert_eq!(outcome["pendingRemoved"], false);
            assert_eq!(outcome["published"], false);
            assert_eq!(outcome["pendingCount"], 1);
        }
        assert_eq!(snapshot(&core)["sequence"], 0);
        assert_eq!(snapshot(&core)["completions"], json!([]));

        // Row turned invalid while staging: pending is still removed but no
        // completion is published and the sequence does not move.
        let stale = after_stage(&core, &key, false, true, Some("rev-a"));
        assert_eq!(stale["action"], "completed");
        assert_eq!(stale["pendingRemoved"], true);
        assert_eq!(stale["published"], false);
        assert_eq!(stale["completion"], Value::Null);
        assert_eq!(stale["pendingCount"], 0);
        assert_eq!(snapshot(&core)["sequence"], 0);
        assert_eq!(completion(&core, "s1", true)["completion"], Value::Null);
        // A second after_stage on the removed key does not complete again.
        let repeat = after_stage(&core, &key, true, true, Some("rev-a"));
        assert_eq!(repeat["action"], "keep");
        assert_eq!(repeat["published"], false);
        assert_eq!(snapshot(&core)["sequence"], 0);
        finish(&core, &key);

        // Fresh job with a valid row publishes proof sequence 1.
        let key_ok = scheduled_job(&core, &d, "s2", "rev-b");
        begin(&core, &key_ok, true, true);
        let completed = after_stage(&core, &key_ok, true, true, Some("rev-b"));
        assert_eq!(completed["action"], "completed");
        assert_eq!(completed["pendingRemoved"], true);
        assert_eq!(completed["published"], true);
        assert_eq!(
            completed["completion"],
            json!({"revision": "rev-b", "sequence": 1})
        );
        finish(&core, &key_ok);
        assert_eq!(
            completion_snapshot(&core),
            json!({
                "directory": d,
                "sequence": 1,
                "completionCount": 1,
                "completions": [{
                    "directory": d,
                    "sessionId": "s2",
                    "revision": "rev-b",
                    "sequence": 1,
                }],
            })
        );
        assert_eq!(
            completion(&core, "s2", true)["completion"],
            json!({"revision": "rev-b", "sequence": 1})
        );
        // Another scope cannot draw the proof.
        assert_eq!(completion(&core, "s2", false)["completion"], Value::Null);
        assert_eq!(
            completion_snapshot(&core)["completions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn completion_sequence_is_monotonic_per_proof_even_for_same_revision() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");

        // s1 rev-a -> completion sequence 1.
        let first = scheduled_job(&core, &d, "s1", "rev-a");
        begin(&core, &first, true, true);
        let done = after_load(&core, &first, true, true, true, Some("rev-a"));
        assert_eq!(done["completion"]["sequence"], 1);
        finish(&core, &first);

        // Token rev-b -> completion sequence 2 overwrites the session proof.
        let second = scheduled_job(&core, &d, "s1", "rev-b");
        begin(&core, &second, true, true);
        let done = after_load(&core, &second, true, true, true, Some("rev-b"));
        assert_eq!(done["completion"]["sequence"], 2);
        finish(&core, &second);
        assert_eq!(
            completion(&core, "s1", true)["completion"],
            json!({"revision": "rev-b", "sequence": 2})
        );

        // Back to rev-a: a new proof of the same revision still gets a new
        // sequence so observers redraw the corrected body.
        let third = scheduled_job(&core, &d, "s1", "rev-a");
        begin(&core, &third, true, true);
        let done = after_load(&core, &third, true, true, true, Some("rev-a"));
        assert_eq!(done["completion"]["sequence"], 3);
        finish(&core, &third);
        assert_eq!(
            completion(&core, "s1", true)["completion"],
            json!({"revision": "rev-a", "sequence": 3})
        );

        // A second session gets sequence 4; both proofs coexist.
        let fourth = scheduled_job(&core, &d, "s2", "rev-x");
        begin(&core, &fourth, true, true);
        let done = after_stage(&core, &fourth, true, true, Some("rev-x"));
        assert_eq!(done["completion"]["sequence"], 4);
        finish(&core, &fourth);

        let snap = completion_snapshot(&core);
        assert_eq!(snap["sequence"], 4);
        assert_eq!(
            snap["completions"],
            json!([
                {
                    "directory": d,
                    "sessionId": "s1",
                    "revision": "rev-a",
                    "sequence": 3,
                },
                {
                    "directory": d,
                    "sessionId": "s2",
                    "revision": "rev-x",
                    "sequence": 4,
                },
            ])
        );
    }

    #[test]
    fn directory_switch_clears_scoped_state_keeps_active_and_sequence() {
        let core = ContentRevisionSyncCore::new();
        let a = dir("host-a");
        let b = dir("host-b");

        schedule(
            &core,
            &a,
            &[row("s1", Some("rev-1")), row("s2", Some("rev-2"))],
        );
        // Prove s1 rev-1 -> sequence 1.
        let key1 = claim(&core, 3)["job"].clone();
        begin(&core, &key1, true, true);
        let done = after_load(&core, &key1, true, true, true, Some("rev-1"));
        assert_eq!(done["completion"]["sequence"], 1);
        finish(&core, &key1);

        // Keep s2 in flight while switching directories.
        let active_old = claim(&core, 3)["job"].clone();
        assert_eq!(active_old, key(&a, "s2", "rev-2"));
        assert_eq!(snapshot(&core)["active"], json!([active_old]));

        let outcome = schedule(
            &core,
            &b,
            &[row("s1", Some("rev-1")), row("s3", Some("rev-3"))],
        );
        assert_eq!(outcome["directoryChanged"], true);
        assert_eq!(outcome["firstObservation"], true);
        assert_eq!(
            outcome["discovered"],
            json!([key(&b, "s1", "rev-1"), key(&b, "s3", "rev-3")])
        );
        assert_eq!(outcome["pendingCount"], 2);
        assert_eq!(outcome["orderCount"], 2);
        assert_eq!(outcome["activeCount"], 1);
        assert_eq!(outcome["completionCount"], 0);

        let state = snapshot(&core);
        assert_eq!(state["directory"], b);
        assert_eq!(state["observed"], json!({"s1": "rev-1", "s3": "rev-3"}));
        assert_eq!(state["active"], json!([active_old]));
        assert_eq!(state["completions"], json!([]));
        assert_eq!(state["sequence"], 1);
        assert_eq!(completion(&core, "s1", true)["completion"], Value::Null);
        assert_eq!(completion_snapshot(&core)["sequence"], 1);

        // The old active task's post-await stage check sees pending gone.
        let stale = after_stage(&core, &active_old, true, true, Some("rev-2"));
        assert_eq!(stale["action"], "keep");
        assert_eq!(finish(&core, &active_old)["released"], true);
        assert_eq!(snapshot(&core)["active"], json!([]));

        // New directory's first proof continues the sequence at 2.
        let new_job = claim(&core, 3)["job"].clone();
        assert_eq!(new_job, key(&b, "s1", "rev-1"));
        begin(&core, &new_job, true, true);
        let done = after_load(&core, &new_job, true, true, true, Some("rev-1"));
        assert_eq!(done["completion"]["sequence"], 2);
        finish(&core, &new_job);
        assert_eq!(
            completion(&core, "s1", true)["completion"],
            json!({"revision": "rev-1", "sequence": 2})
        );
    }

    #[test]
    fn invalidate_handles_directory_change_and_clear_while_keeping_sequence() {
        let core = ContentRevisionSyncCore::new();
        let a = dir("host-a");
        let b = dir("host-b");

        schedule(
            &core,
            &a,
            &[row("s1", Some("rev-1")), row("s2", Some("rev-2"))],
        );
        let job = claim(&core, 3)["job"].clone();
        begin(&core, &job, true, true);
        after_load(&core, &job, true, true, true, Some("rev-1"));
        finish(&core, &job);
        let active = claim(&core, 3)["job"].clone();

        // Same identity is a no-op.
        let same = invalidate(&core, &json!({"directory": a}));
        assert_eq!(same["changed"], false);
        assert_eq!(same["cleared"], false);
        assert_eq!(same["clearedPending"], 0);
        assert_eq!(same["pendingCount"], 1);
        assert_eq!(same["activeCount"], 1);
        assert_eq!(same["completionCount"], 1);

        // Different identity clears scoped state, keeps active and sequence.
        let switched = invalidate(&core, &json!({"directory": b}));
        assert_eq!(switched["changed"], true);
        assert_eq!(switched["cleared"], true);
        assert_eq!(switched["directory"], b);
        assert_eq!(switched["clearedObserved"], 2);
        assert_eq!(switched["clearedPending"], 1);
        assert_eq!(switched["clearedCompletions"], 1);
        assert_eq!(switched["observedCount"], 0);
        assert_eq!(switched["pendingCount"], 0);
        assert_eq!(switched["orderCount"], 0);
        assert_eq!(switched["activeCount"], 1);
        assert_eq!(switched["completionCount"], 0);
        assert_eq!(switched["sequence"], 1);
        assert_eq!(snapshot(&core)["active"], json!([active]));

        // Clearing adopts no directory.
        let cleared = invalidate(&core, &Value::Null);
        assert_eq!(cleared["changed"], true);
        assert_eq!(cleared["cleared"], true);
        assert_eq!(cleared["directory"], Value::Null);
        assert_eq!(cleared["sequence"], 1);
        assert_eq!(cleared["activeCount"], 1);

        // Clearing an already empty scope is idempotent.
        let again = invalidate(&core, &json!({}));
        assert_eq!(again["changed"], false);
        assert_eq!(again["cleared"], false);
        assert_eq!(again["directory"], Value::Null);
        assert_eq!(again["sequence"], 1);

        // Full clear drops active leases too, keeps the sequence, and returns
        // the new snapshot (FFI wrapper contract).
        let cleared_snapshot = parse(&core.clear());
        assert_eq!(cleared_snapshot["directory"], Value::Null);
        assert_eq!(cleared_snapshot["sequence"], 1);
        assert_eq!(cleared_snapshot["pending"], json!([]));
        assert_eq!(cleared_snapshot["active"], json!([]));
        assert_eq!(cleared_snapshot["observed"], json!({}));
        assert_eq!(cleared_snapshot["completions"], json!([]));
        assert_eq!(snapshot(&core), cleared_snapshot);
    }

    #[test]
    fn malformed_requests_return_errors_without_mutating_state() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");
        schedule(&core, &d, &[row("s1", Some("rev-1"))]);

        assert!(core.schedule_json("{}").is_err());
        assert!(core
            .schedule_json(&json!({"directory": d}).to_string())
            .is_err());
        assert!(core.schedule_json("not json").is_err());
        assert!(core.begin_job_json("{}").is_err());
        assert!(core
            .begin_job_json(&json!({"key": key(&d, "s1", "rev-1")}).to_string())
            .is_err());
        assert!(core.after_load_json("null").is_err());
        assert!(core.after_stage_json("null").is_err());
        assert!(core.finish_job_json("null").is_err());
        assert!(core
            .completion_json(&json!({"sessionId": "s1"}).to_string())
            .is_err());
        assert!(core.invalidate_json("42").is_err());

        // None of those inputs disturbed the scheduled job.
        let state = snapshot(&core);
        assert_eq!(state["directory"], d);
        assert_eq!(state["pending"], json!([key(&d, "s1", "rev-1")]));
        assert_eq!(state["observed"], json!({"s1": "rev-1"}));
    }

    #[test]
    fn ffi_schedule_claim_finish_and_completion_shapes() {
        let core = ContentRevisionSyncCore::new();
        let schedule = parse(
            &core
                .schedule(
                    r#"{"hostId":"h","directoryGeneration":1}"#,
                    r#"[{"sessionId":"s1","contentRevision":"rev-a"}]"#,
                )
                .expect("schedule"),
        );
        assert_eq!(schedule["directoryChanged"], true);
        assert_eq!(schedule["hasQueued"], true);
        assert_eq!(schedule["queuedCount"], 1);
        assert_eq!(schedule["queued"].as_array().unwrap().len(), 1);
        assert_eq!(schedule["queued"][0]["sessionId"], "s1");
        assert_eq!(schedule["queued"][0]["revision"], "rev-a");
        assert_eq!(schedule["pendingCount"], 1);
        assert_eq!(schedule["activeCount"], 0);

        let job = core.claim_next().expect("job");
        assert_eq!(parse(&job)["sessionId"], "s1");
        let finish = parse(
            &core
                .finish(&job, r#"{"kind":"proven","rowValid":true}"#)
                .expect("finish"),
        );
        assert_eq!(finish["action"], "completed");
        assert_eq!(finish["released"], true);
        assert_eq!(finish["published"], true);
        assert_eq!(finish["completion"]["revision"], "rev-a");
        assert_eq!(finish["completion"]["sequence"], 1);
        assert_eq!(finish["activeCount"], 0);

        let proof = parse(&core.completion("s1", true).expect("proof"));
        assert_eq!(proof["revision"], "rev-a");
        assert_eq!(proof["sequence"], 1);
        assert!(core.completion("s1", false).is_none());
        assert!(core.claim_next().is_none());
        assert_eq!(parse(&core.snapshot())["pending"], json!([]));

        // retry keeps pending; discard drops it; invalid kind is rejected.
        assert_eq!(core.claim_next(), None, "nothing left pending after proven");
        let _ = core.schedule(
            r#"{"hostId":"h","directoryGeneration":1}"#,
            r#"[{"sessionId":"s2","contentRevision":"rev-b"},{"sessionId":"s3","contentRevision":"rev-c"}]"#,
        );
        let job2 = core.claim_next().expect("s2 job");
        let retried = parse(&core.finish(&job2, r#"{"kind":"retry"}"#).expect("retry"));
        assert_eq!(retried["action"], "retry");
        assert_eq!(retried["completion"], Value::Null);
        assert_eq!(retried["pendingCount"], 2);
        let job3 = core.claim_next().expect("s3 job?");
        // s2 is pending but no longer queued; claim only has order s3.
        assert_eq!(parse(&job3)["sessionId"], "s3");
        let discarded = parse(
            &core
                .finish(&job3, r#"{"kind":"discard"}"#)
                .expect("discard"),
        );
        assert_eq!(discarded["pendingRemoved"], true);
        assert_eq!(discarded["completion"], Value::Null);
        assert_eq!(discarded["pendingCount"], 1);
        assert!(core.finish(&job2, r#"{"kind":"bogus"}"#).is_err());
    }

    #[test]
    fn clear_drops_active_leases_and_keeps_monotonic_sequence() {
        let core = ContentRevisionSyncCore::new();
        let d = dir("host-a");
        let job = scheduled_job(&core, &d, "s1", "rev-a");
        after_load(&core, &job, true, true, true, Some("rev-a"));
        finish(&core, &job);

        // A second job is left active when clear runs.
        schedule(&core, &d, &[row("s2", Some("rev-b"))]);
        let active = claim(&core, 3)["job"].clone();
        assert_eq!(active["sessionId"], "s2");
        let cleared = parse(&core.clear());
        assert_eq!(cleared["directory"], Value::Null);
        assert_eq!(cleared["pending"], json!([]));
        assert_eq!(cleared["active"], json!([]));
        assert_eq!(cleared["observed"], json!({}));
        assert_eq!(cleared["completions"], json!([]));
        assert_eq!(cleared["sequence"], 1);

        // New proof in a new directory continues at sequence 2.
        let b = dir("host-b");
        let next = scheduled_job(&core, &b, "s2", "rev-b");
        begin(&core, &next, true, true);
        let done = after_load(&core, &next, true, true, true, Some("rev-b"));
        assert_eq!(done["completion"]["sequence"], 2);
    }

    #[test]
    fn json_helpers_round_trip_identity_and_key() {
        let d = dir("host-a");
        let identity = SessionDirectoryIdentity::from_value(&parse_json(&d.to_string()).unwrap())
            .expect("identity");
        assert_eq!(identity.host_id, "host-a");
        assert_eq!(identity.engine.as_deref(), Some("dsh"));
        assert_eq!(identity.account_id.as_deref(), Some("acct-a"));
        assert_eq!(identity.selection_generation, 1);
        assert_eq!(identity.directory_generation, 2);
        assert_eq!(
            parse_json(&identity.to_json()).unwrap(),
            parse_json(&d.to_string()).unwrap()
        );

        let key_value = key(&d, "s1", "rev-a");
        let sync_key =
            ContentRevisionSyncKey::from_value(&parse_json(&key_value.to_string()).unwrap())
                .expect("key");
        assert_eq!(sync_key.session_id, "s1");
        assert_eq!(sync_key.revision, "rev-a");
        assert_eq!(
            parse_json(&sync_key.to_json()).unwrap(),
            parse_json(&key_value.to_string()).unwrap()
        );
    }
}
