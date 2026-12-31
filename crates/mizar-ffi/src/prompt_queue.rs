//! UniFFI face for the held-prompt state owner.
//!
//! `PromptQueueCore` in `mizar-session` owns the pending/delivered prompt maps,
//! held-delivery attempts and in-flight sends. The shell keeps only the timer
//! task and the socket call.

use std::sync::{Mutex, MutexGuard};

use mizar_session::PromptQueueCore as SessionPromptQueueCore;

use crate::FfiError;

/// The shell's held-prompt queue state.
#[derive(uniffi::Object)]
pub struct PromptQueueCore {
    inner: Mutex<SessionPromptQueueCore>,
}

#[uniffi::export]
impl PromptQueueCore {
    /// An empty queue.
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(SessionPromptQueueCore::new()),
        }
    }

    /// Full deterministic state JSON for diagnostics and tests.
    pub fn snapshot_json(&self) -> String {
        self.lock().snapshot_json()
    }

    /// One pending prompt as JSON, or `"null"`.
    pub fn pending_prompt_json(&self, session_id: String) -> String {
        self.lock().pending_prompt_json(&session_id)
    }

    /// All pending prompts as a JSON array.
    pub fn pending_prompts_json(&self) -> String {
        self.lock().pending_prompts_json()
    }

    /// One delivered prompt as JSON, or `"null"`.
    pub fn delivered_prompt_json(&self, session_id: String) -> String {
        self.lock().delivered_prompt_json(&session_id)
    }

    /// All delivered prompts as a JSON array.
    pub fn delivered_prompts_json(&self) -> String {
        self.lock().delivered_prompts_json()
    }

    /// Whether any session holds a prompt.
    pub fn has_pending(&self) -> bool {
        self.lock().has_pending()
    }

    /// Number of sessions holding a prompt.
    pub fn pending_count(&self) -> u32 {
        self.lock().pending_count() as u32
    }

    /// Number of automatic held deliveries tracked.
    pub fn held_delivery_count(&self) -> u32 {
        self.lock().held_delivery_count() as u32
    }

    /// Hold or append a prompt.
    pub fn hold_json(&self, input_json: String, now_ms: i64) -> Result<String, FfiError> {
        self.lock()
            .hold_json(&input_json, now_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Take the held prompt back for the field.
    pub fn take_json(&self, session_id: String) -> String {
        self.lock().take_json(&session_id)
    }

    /// Discard the held prompt.
    pub fn discard_json(&self, session_id: String) -> String {
        self.lock().discard_json(&session_id)
    }

    /// Acknowledge the delivered prompt shown by the conversation screen.
    pub fn acknowledge_delivered_json(&self, input_json: String) -> Result<String, FfiError> {
        self.lock()
            .acknowledge_delivered_json(&input_json)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Start automatic deliveries whose turn has ended.
    pub fn due_json(&self, env_json: String, now_ms: i64) -> Result<String, FfiError> {
        self.lock()
            .due_json(&env_json, now_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Begin one manual hand-over.
    pub fn manual_delivery_begin_json(
        &self,
        input_json: String,
        now_ms: i64,
    ) -> Result<String, FfiError> {
        self.lock()
            .manual_delivery_begin_json(&input_json, now_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Finish one manual hand-over.
    pub fn manual_delivery_finish_json(
        &self,
        input_json: String,
        now_ms: i64,
    ) -> Result<String, FfiError> {
        self.lock()
            .manual_delivery_finish_json(&input_json, now_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Advance one automatic delivery attempt.
    pub fn automatic_delivery_step_json(
        &self,
        input_json: String,
        now_ms: i64,
    ) -> Result<String, FfiError> {
        self.lock()
            .automatic_delivery_step_json(&input_json, now_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Finish one automatic delivery attempt.
    pub fn automatic_delivery_finish_json(
        &self,
        input_json: String,
        now_ms: i64,
    ) -> Result<String, FfiError> {
        self.lock()
            .automatic_delivery_finish_json(&input_json, now_ms)
            .map_err(|_| FfiError::BadPayload)
    }

    /// Drop all prompts and scheduled deliveries when the host changes.
    pub fn clear_for_host_switch_json(&self) -> String {
        self.lock().clear_for_host_switch_json()
    }
}

impl Default for PromptQueueCore {
    fn default() -> Self {
        Self::new()
    }
}

impl PromptQueueCore {
    fn lock(&self) -> MutexGuard<'_, SessionPromptQueueCore> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }
}
