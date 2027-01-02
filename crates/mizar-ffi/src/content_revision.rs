//! UniFFI owner for trusted content-revision re-stage decisions.
//!
//! The shell keeps running the async TaskGroup, cache reads/writes and network
//! replacement, then reports validity through `finish`. This wrapper holds the
//! pure `mizar_store::ContentRevisionSyncCore` state behind one mutex so a
//! future Swift adapter can hold it as a UniFFI object.

use std::sync::{Mutex, MutexGuard};

use mizar_store::ContentRevisionSyncCore as Core;

use crate::FfiError;

/// The shell's content-revision re-stage state machine.
#[derive(uniffi::Object)]
pub struct ContentRevisionSyncCore {
    inner: Mutex<Core>,
}

#[uniffi::export]
impl ContentRevisionSyncCore {
    /// An empty state machine with no current directory.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Core::new()),
        }
    }

    /// Adopt one catalog answer's directory identity and active rows.
    ///
    /// `directory_json` is the `SessionDirectoryIdentity` object;
    /// `active_rows_json` is an array of rows carrying `sessionId`, optional
    /// `origin` and optional `contentRevision`. Returns the schedule JSON:
    /// `directoryChanged`, `queued`, `pendingCount`, `activeCount`, `hasQueued`.
    pub fn schedule(
        &self,
        directory_json: String,
        active_rows_json: String,
    ) -> Result<String, FfiError> {
        lock(&self.inner)
            .schedule(&directory_json, &active_rows_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Pop the next eligible job, mark it active, and return its key JSON or
    /// `null` when nothing is claimable.
    pub fn claim_next(&self) -> Option<String> {
        lock(&self.inner).claim_next()
    }

    /// Release one claimed job and apply its outcome (`proven`/`retry`/
    /// `discard`). Returns the finish result JSON.
    pub fn finish(&self, job_json: String, outcome_json: String) -> Result<String, FfiError> {
        lock(&self.inner)
            .finish(&job_json, &outcome_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Classify a page against the stored revision. The request object carries
    /// optional `pageRevision`, `knownRevision` and `baselineRevision`; returns
    /// `{"verdict":"fresh"|"unknown"|"refused"}`.
    pub fn page_verdict(&self, request_json: String) -> Result<String, FfiError> {
        lock(&self.inner)
            .page_verdict(&request_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// The completion proof `{"revision":"...","sequence":int}` for one session
    /// while the caller confirms the directory is still current, or `null`.
    pub fn completion(&self, session_id: String, directory_valid: bool) -> Option<String> {
        lock(&self.inner).completion(&session_id, directory_valid)
    }

    /// Drop all state including active leases and forget the directory while
    /// retaining the monotonic completion sequence. Returns the new snapshot.
    pub fn invalidate(&self) -> String {
        lock(&self.inner).invalidate()
    }

    /// Alias for [`Self::invalidate`].
    pub fn clear(&self) -> String {
        lock(&self.inner).clear()
    }

    /// Claim the drain gate. True only when the caller should spawn the drain.
    pub fn start_drain(&self) -> bool {
        lock(&self.inner).start_drain()
    }

    /// Clear the drain gate after the TaskGroup drained. True asks the caller
    /// to start the drain again because an answer landed meanwhile.
    pub fn finish_drain(&self) -> bool {
        lock(&self.inner).finish_drain()
    }

    /// The adopted directory identity as JSON, or `"null"`.
    pub fn directory_json(&self) -> String {
        lock(&self.inner).directory_json()
    }

    /// `AppModel.verifiedContentRevision`: trim only to decide emptiness.
    pub fn verified_revision(&self, value: Option<String>) -> Option<String> {
        mizar_store::verified_content_revision(value.as_deref())
    }

    /// `AppModel.literalRevision`: whitespace only decides emptiness.
    pub fn literal_revision(&self, value: Option<String>) -> Option<String> {
        mizar_store::literal_revision(value.as_deref())
    }

    /// `AppModel.pageVerdict`: classify a page against the stored revision.
    pub fn classify_page(
        &self,
        page_revision: Option<String>,
        known_revision: Option<String>,
        baseline_revision: Option<String>,
    ) -> String {
        mizar_store::page_verdict(
            page_revision.as_deref(),
            known_revision.as_deref(),
            baseline_revision.as_deref(),
        )
        .as_str()
        .to_string()
    }

    /// The revision branch of `AppModel.sessionRebuildRowsMatchSource`.
    pub fn source_revisions_match(
        &self,
        current_revision: Option<String>,
        captured_revision: Option<String>,
        current_updated_at: f64,
        captured_updated_at: f64,
    ) -> bool {
        mizar_store::source_revisions_match(
            current_revision.as_deref(),
            captured_revision.as_deref(),
            current_updated_at,
            captured_updated_at,
        )
    }

    /// Full deterministic state snapshot JSON.
    pub fn snapshot(&self) -> String {
        lock(&self.inner).snapshot()
    }
}

impl Default for ContentRevisionSyncCore {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mizar_protocol::{parse_json, JsonValue};

    fn parse(text: &str) -> JsonValue {
        parse_json(text).expect("valid json")
    }

    #[test]
    fn schedule_claim_finish_and_completion_round_trip() {
        let core = ContentRevisionSyncCore::new();
        let schedule = parse(
            &core
                .schedule(
                    r#"{"hostId":"h","directoryGeneration":1}"#.to_string(),
                    r#"[{"sessionId":"s1","contentRevision":"rev-a"}]"#.to_string(),
                )
                .expect("schedule"),
        );
        assert_eq!(
            schedule
                .get("directoryChanged")
                .and_then(JsonValue::as_bool),
            Some(true)
        );
        let job = core.claim_next().expect("job");
        let finish = parse(
            &core
                .finish(job, r#"{"kind":"proven","rowValid":true}"#.to_string())
                .expect("finish"),
        );
        assert_eq!(
            finish
                .get("completion")
                .and_then(|value| value.get("revision"))
                .and_then(JsonValue::as_str),
            Some("rev-a")
        );
        let proof = parse(&core.completion("s1".to_string(), true).expect("proof"));
        assert_eq!(proof.get("sequence").and_then(JsonValue::as_i64), Some(1));
        assert!(core.completion("s1".to_string(), false).is_none());
        assert!(core.claim_next().is_none());
    }

    #[test]
    fn invalid_inputs_map_to_bad_payload_and_clear_drops_state() {
        let core = ContentRevisionSyncCore::new();
        assert!(matches!(
            core.schedule("not-json".to_string(), "[]".to_string()),
            Err(FfiError::BadPayload)
        ));
        assert!(matches!(
            core.page_verdict(r#"{"knownRevision":7}"#.to_string()),
            Err(FfiError::BadPayload)
        ));
        let _ = core.schedule(
            r#"{"hostId":"h"}"#.to_string(),
            r#"[{"sessionId":"s1","contentRevision":"rev-a"}]"#.to_string(),
        );
        let cleared = parse(&core.clear());
        assert!(matches!(cleared.get("directory"), Some(JsonValue::Null)));
        assert_eq!(
            parse(&core.snapshot())
                .get("pending")
                .and_then(|value| match value {
                    JsonValue::Array(items) => Some(items.len()),
                    _ => None,
                }),
            Some(0)
        );
    }

    #[test]
    fn page_verdict_exposes_the_json_contract() {
        let core = ContentRevisionSyncCore::new();
        let verdict = parse(
            &core
                .page_verdict(
                    r#"{"pageRevision":null,"knownRevision":"rev-b","baselineRevision":"rev-b"}"#
                        .to_string(),
                )
                .expect("verdict"),
        );
        assert_eq!(
            verdict.get("verdict").and_then(JsonValue::as_str),
            Some("unknown")
        );
    }
}
