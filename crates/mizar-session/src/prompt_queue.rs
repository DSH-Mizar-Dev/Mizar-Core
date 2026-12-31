//! Held-prompt queue decisions, ported from iOS 1.0.4 `AppModel`/`HeldPrompt`.
//!
//! The core owns the pending prompt bars, delivered prompt moments, automatic
//! delivery tasks/tokens, attempt counters and in-flight sends. The shell still
//! performs the network call and sleeps its timer, but every state transition
//! and every retry/stall/drop decision runs here.
//!
//! JSON shapes for [`PendingPrompt`] and [`DeliveredPrompt`] match the Swift
//! synthesized `Codable` encodings (`id` is a UUID string). `now_ms` is an
//! injected wall clock in epoch milliseconds; the Swift held-prompt types carry
//! no expiry or timestamp fields, so timings live in a sidecar snapshot map and
//! drive retry scheduling instead of adding keys to those two shapes.

use std::collections::{BTreeMap, BTreeSet};

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Map, Value};

/// `AppModel.heldDeliveryAttempts`.
pub const HELD_DELIVERY_ATTEMPTS: u32 = 3;

/// `Task.sleep(for: .seconds(attempt == 0 ? 2 : 4))` after attempts 0 and 1.
pub const HELD_DELIVERY_RETRY_DELAYS_MS: [i64; 2] = [2_000, 4_000];

/// `MizarKit.PromptMode`: how the host takes a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptMode {
    /// Start it when the running turn ends.
    Queue,
    /// Feed it to the running turn as guidance.
    Steer,
}

impl PromptMode {
    /// Wire name, matching the Swift raw value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Steer => "steer",
        }
    }

    /// Parse the wire name. Unknown names are rejected.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "queue" => Some(Self::Queue),
            "steer" => Some(Self::Steer),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingPrompt {
    id: String,
    session_id: String,
    text: String,
    automatic_delivery_stalled: bool,
    held_at_ms: i64,
    updated_at_ms: i64,
}

impl PendingPrompt {
    /// Exact Swift `PendingPrompt` Codable shape. Timings stay sidecar.
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "sessionId": self.session_id,
            "text": self.text,
            "automaticDeliveryStalled": self.automatic_delivery_stalled,
        })
    }

    /// `PendingPrompt.append(_:)`: later text joins with a newline.
    fn append(&mut self, more: &str, now_ms: i64) {
        if more.is_empty() {
            return;
        }
        if self.text.is_empty() {
            self.text = more.to_string();
        } else {
            self.text.push('\n');
            self.text.push_str(more);
        }
        self.updated_at_ms = now_ms;
    }

    /// `PendingPrompt.prepend(_:)`: a refused earlier prompt goes in front.
    fn prepend(&mut self, earlier: &str, now_ms: i64) {
        if earlier.is_empty() {
            return;
        }
        if self.text.is_empty() {
            self.text = earlier.to_string();
        } else {
            self.text = format!("{earlier}\n{}", self.text);
        }
        self.updated_at_ms = now_ms;
    }

    /// `PendingPrompt.stallAutomaticDelivery()`.
    fn stall(&mut self) {
        self.automatic_delivery_stalled = true;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DeliveredPrompt {
    id: String,
    session_id: String,
    text: String,
    delivered_at_ms: i64,
}

impl DeliveredPrompt {
    /// Exact Swift `DeliveredPrompt` Codable shape.
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "sessionId": self.session_id,
            "text": self.text,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HeldDelivery {
    token: String,
    session_id: String,
    attempts_started: u32,
    next_attempt_at_ms: Option<i64>,
    started_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InFlightDelivery {
    delivery_id: String,
    session_id: String,
    held: PendingPrompt,
    mode: PromptMode,
    manual: bool,
    auto_token: Option<String>,
    attempt_index: u32,
    host_id: Option<String>,
    started_at_ms: i64,
}

/// AppModel's held-prompt state machine.
///
/// All state lives in memory; callers pass one coarse JSON event per transition
/// and receive a coarse JSON outcome. Generated identities are deterministic
/// UUID strings local to this core instance (the Swift types only require a
/// stable `UUID` string while the process lives).
#[derive(Debug, Default)]
pub struct PromptQueueCore {
    pending: BTreeMap<String, PendingPrompt>,
    delivered: BTreeMap<String, DeliveredPrompt>,
    held_deliveries: BTreeMap<String, HeldDelivery>,
    delivering: BTreeSet<String>,
    in_flight: BTreeMap<String, InFlightDelivery>,
    next_id: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HoldInput {
    session_id: String,
    text: String,
    #[serde(default)]
    historical: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionStateInput {
    session_id: String,
    running: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DueEnvInput {
    ready: bool,
    connected: bool,
    #[serde(default)]
    sessions: Vec<SessionStateInput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RowStateInput {
    running: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManualBeginInput {
    session_id: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    host_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManualFinishInput {
    session_id: String,
    delivery_id: String,
    accepted: bool,
    #[serde(default)]
    host_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AutoStepInput {
    session_id: String,
    token: String,
    #[serde(default)]
    row: Option<RowStateInput>,
    #[serde(default)]
    host_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AutoFinishInput {
    session_id: String,
    delivery_id: String,
    accepted: bool,
    #[serde(default)]
    host_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcknowledgeInput {
    session_id: String,
    id: String,
}

fn decode<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|_| "badPayload".to_string())
}

fn encode(value: Value) -> String {
    serde_json::to_string(&value).unwrap_or_else(|_| "null".to_string())
}

fn bad_payload() -> String {
    "badPayload".to_string()
}

impl PromptQueueCore {
    /// An empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    fn next_uuid(&mut self) -> String {
        self.next_id = self.next_id.wrapping_add(1);
        format!("00000000-0000-4000-8000-{:012X}", self.next_id)
    }

    fn pending_value(&self, session_id: &str) -> Value {
        self.pending
            .get(session_id)
            .map(PendingPrompt::to_json)
            .unwrap_or(Value::Null)
    }

    fn delivered_value(&self, session_id: &str) -> Value {
        self.delivered
            .get(session_id)
            .map(DeliveredPrompt::to_json)
            .unwrap_or(Value::Null)
    }

    fn restore_pending(&mut self, held: PendingPrompt, now_ms: i64) {
        let session_id = held.session_id.clone();
        if let Some(existing) = self.pending.get_mut(&session_id) {
            existing.prepend(&held.text, now_ms);
        } else {
            self.pending.insert(session_id, held);
        }
    }

    fn pending_stalled(&self, session_id: &str) -> bool {
        self.pending
            .get(session_id)
            .is_some_and(|held| held.automatic_delivery_stalled)
    }

    // MARK: - Queries

    /// Whole queue snapshot with exact Swift prompt shapes and sidecar timings.
    pub fn snapshot_json(&self) -> String {
        let pending_prompts: Map<String, Value> = self
            .pending
            .iter()
            .map(|(session_id, held)| (session_id.clone(), held.to_json()))
            .collect();
        let delivered_prompts: Map<String, Value> = self
            .delivered
            .iter()
            .map(|(session_id, delivered)| (session_id.clone(), delivered.to_json()))
            .collect();
        let held_deliveries: Map<String, Value> = self
            .held_deliveries
            .iter()
            .map(|(session_id, delivery)| {
                (
                    session_id.clone(),
                    json!({
                        "token": delivery.token,
                        "sessionId": delivery.session_id,
                        "attemptsStarted": delivery.attempts_started,
                        "maxAttempts": HELD_DELIVERY_ATTEMPTS,
                        "nextAttemptAtMs": delivery.next_attempt_at_ms,
                        "startedAtMs": delivery.started_at_ms,
                    }),
                )
            })
            .collect();
        let in_flight: Map<String, Value> = self
            .in_flight
            .iter()
            .map(|(session_id, delivery)| {
                (
                    session_id.clone(),
                    json!({
                        "deliveryId": delivery.delivery_id,
                        "sessionId": delivery.session_id,
                        "text": delivery.held.text,
                        "mode": delivery.mode.as_str(),
                        "manual": delivery.manual,
                        "attemptIndex": delivery.attempt_index,
                        "hostId": delivery.host_id,
                        "startedAtMs": delivery.started_at_ms,
                    }),
                )
            })
            .collect();
        let delivering: Vec<Value> = self
            .delivering
            .iter()
            .map(|session_id| Value::String(session_id.clone()))
            .collect();
        let pending_timings: Map<String, Value> = self
            .pending
            .iter()
            .map(|(session_id, held)| {
                (
                    session_id.clone(),
                    json!({
                        "heldAtMs": held.held_at_ms,
                        "updatedAtMs": held.updated_at_ms,
                    }),
                )
            })
            .collect();
        let delivered_timings: Map<String, Value> = self
            .delivered
            .iter()
            .map(|(session_id, delivered)| {
                (
                    session_id.clone(),
                    json!({"deliveredAtMs": delivered.delivered_at_ms}),
                )
            })
            .collect();
        encode(json!({
            "pendingPrompts": Value::Object(pending_prompts),
            "deliveredPrompts": Value::Object(delivered_prompts),
            "heldDeliveries": Value::Object(held_deliveries),
            "deliveringHeldPrompts": Value::Array(delivering),
            "inFlight": Value::Object(in_flight),
            "pendingTimings": Value::Object(pending_timings),
            "deliveredTimings": Value::Object(delivered_timings),
            "pendingCount": self.pending.len(),
            "deliveredCount": self.delivered.len(),
            "heldDeliveryCount": self.held_deliveries.len(),
        }))
    }

    /// One session's held prompt, or `null`.
    pub fn pending_prompt_json(&self, session_id: &str) -> String {
        encode(self.pending_value(session_id))
    }

    /// Every held prompt keyed by session id.
    pub fn pending_prompts_json(&self) -> String {
        let map: Map<String, Value> = self
            .pending
            .iter()
            .map(|(session_id, held)| (session_id.clone(), held.to_json()))
            .collect();
        encode(Value::Object(map))
    }

    /// One session's latest delivered prompt, or `null`.
    pub fn delivered_prompt_json(&self, session_id: &str) -> String {
        encode(self.delivered_value(session_id))
    }

    /// Every latest delivered prompt keyed by session id.
    pub fn delivered_prompts_json(&self) -> String {
        let map: Map<String, Value> = self
            .delivered
            .iter()
            .map(|(session_id, delivered)| (session_id.clone(), delivered.to_json()))
            .collect();
        encode(Value::Object(map))
    }

    /// `!pendingPrompts.isEmpty` (`runningPollInterval` uses this).
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Number of sessions currently holding a prompt.
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Number of automatic deliveries currently tracked.
    pub fn held_delivery_count(&self) -> usize {
        self.held_deliveries.len()
    }

    // MARK: - Hold / take / discard

    /// `AppModel.holdPrompt(_:for:)`.
    ///
    /// Input: `{sessionId, text, historical?}`. Trims whitespace/newlines,
    /// rejects empty or historical sessions, appends to an existing bar with a
    /// newline, or starts a new bar with a fresh id.
    pub fn hold_json(&mut self, input_json: &str, now_ms: i64) -> Result<String, String> {
        let input: HoldInput = decode(input_json)?;
        let HoldInput {
            session_id,
            text,
            historical,
        } = input;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Ok(encode(json!({
                "held": false,
                "created": false,
                "reason": "empty",
                "sessionId": session_id,
                "pendingPrompt": self.pending_value(&session_id),
                "logs": [],
            })));
        }
        if historical {
            return Ok(encode(json!({
                "held": false,
                "created": false,
                "reason": "historical",
                "sessionId": session_id,
                "pendingPrompt": self.pending_value(&session_id),
                "logs": [],
            })));
        }
        let created;
        let log;
        if let Some(existing) = self.pending.get_mut(&session_id) {
            existing.append(trimmed, now_ms);
            created = false;
            log = format!("held another prompt for {session_id} until its turn ends");
        } else {
            let id = self.next_uuid();
            self.pending.insert(
                session_id.clone(),
                PendingPrompt {
                    id,
                    session_id: session_id.clone(),
                    text: trimmed.to_string(),
                    automatic_delivery_stalled: false,
                    held_at_ms: now_ms,
                    updated_at_ms: now_ms,
                },
            );
            created = true;
            log = format!("held a prompt for {session_id} until its turn ends");
        }
        Ok(encode(json!({
            "held": true,
            "created": created,
            "reason": null,
            "sessionId": session_id,
            "pendingPrompt": self.pending_value(&session_id),
            "logs": [log],
        })))
    }

    /// `AppModel.takePendingPrompt(for:)`.
    ///
    /// Returns the removed prompt and cancels any sleeping automatic delivery.
    /// With nothing held, returns `null` and leaves an in-flight delivery alone.
    pub fn take_json(&mut self, session_id: &str) -> String {
        let Some(held) = self.pending.remove(session_id) else {
            return encode(json!({
                "taken": null,
                "cancelledToken": null,
                "pendingPrompt": null,
                "logs": [],
            }));
        };
        let cancelled_token = self
            .held_deliveries
            .remove(session_id)
            .map(|delivery| delivery.token);
        let log = format!("held prompt for {session_id} taken back to the field");
        encode(json!({
            "taken": held.to_json(),
            "cancelledToken": cancelled_token,
            "pendingPrompt": null,
            "logs": [log],
        }))
    }

    /// `AppModel.discardPendingPrompt(for:)`.
    pub fn discard_json(&mut self, session_id: &str) -> String {
        if self.pending.remove(session_id).is_none() {
            return encode(json!({
                "discarded": false,
                "cancelledToken": null,
                "pendingPrompt": null,
                "logs": [],
            }));
        }
        let cancelled_token = self
            .held_deliveries
            .remove(session_id)
            .map(|delivery| delivery.token);
        let log = format!("held prompt for {session_id} discarded");
        encode(json!({
            "discarded": true,
            "cancelledToken": cancelled_token,
            "pendingPrompt": null,
            "logs": [log],
        }))
    }

    // MARK: - Delivered prompts

    /// `AppModel.acknowledgeDeliveredPrompt(_:)`.
    ///
    /// Input is a delivered prompt (or `{sessionId, id}`). Removes the moment
    /// only when the id is still the latest for that session.
    pub fn acknowledge_delivered_json(&mut self, input_json: &str) -> Result<String, String> {
        let input: AcknowledgeInput = decode(input_json)?;
        let session_id = input.session_id;
        let matches = self
            .delivered
            .get(&session_id)
            .is_some_and(|delivered| delivered.id == input.id);
        if matches {
            self.delivered.remove(&session_id);
        }
        Ok(encode(json!({
            "acknowledged": matches,
            "sessionId": session_id,
            "deliveredPrompt": self.delivered_value(&session_id),
        })))
    }

    // MARK: - Due automatic deliveries

    /// `AppModel.deliverHeldPromptsIfDue()`.
    ///
    /// Input: `{ready, connected, sessions: [{sessionId, running}]}` (extra row
    /// fields are ignored). Starts one automatic delivery per due session and
    /// returns its token; the shell spawns a task per start and feeds it to
    /// [`Self::automatic_delivery_step_json`].
    pub fn due_json(&mut self, env_json: &str, now_ms: i64) -> Result<String, String> {
        let env: DueEnvInput = decode(env_json)?;
        if self.pending.is_empty() || !env.ready || !env.connected {
            return Ok(encode(json!({"starts": []})));
        }
        let session_ids: Vec<String> = self.pending.keys().cloned().collect();
        let mut starts = Vec::new();
        for session_id in session_ids {
            if self.pending_stalled(&session_id) {
                continue;
            }
            if self.held_deliveries.contains_key(&session_id)
                || self.delivering.contains(&session_id)
            {
                continue;
            }
            let Some(row) = env.sessions.iter().find(|row| row.session_id == session_id) else {
                continue;
            };
            if row.running {
                continue;
            }
            let token = self.next_uuid();
            self.held_deliveries.insert(
                session_id.clone(),
                HeldDelivery {
                    token: token.clone(),
                    session_id: session_id.clone(),
                    attempts_started: 0,
                    next_attempt_at_ms: None,
                    started_at_ms: now_ms,
                },
            );
            starts.push(json!({
                "sessionId": session_id,
                "token": token,
                "maxAttempts": HELD_DELIVERY_ATTEMPTS,
                "startedAtMs": now_ms,
            }));
        }
        Ok(encode(json!({"starts": starts})))
    }

    // MARK: - Manual delivery (bar send button)

    /// Begin `AppModel.sendPendingPrompt(for:as:)`.
    ///
    /// Input: `{sessionId, mode?, hostId?}`. Returns `{started:false,
    /// reason:"busy"}` without touching anything while another delivery for
    /// the session is in flight; otherwise cancels a sleeping automatic retry
    /// and takes the held prompt into an in-flight request.
    pub fn manual_delivery_begin_json(
        &mut self,
        input_json: &str,
        now_ms: i64,
    ) -> Result<String, String> {
        let input: ManualBeginInput = decode(input_json)?;
        let mode = match input.mode.as_deref() {
            None => PromptMode::Queue,
            Some(raw) => PromptMode::parse(raw).ok_or_else(bad_payload)?,
        };
        let session_id = input.session_id;
        if self.delivering.contains(&session_id) {
            return Ok(encode(json!({
                "started": false,
                "reason": "busy",
                "sessionId": session_id,
                "deliveryId": null,
                "mode": null,
                "text": null,
                "cancelledToken": null,
                "pendingPrompt": self.pending_value(&session_id),
                "delivering": true,
                "logs": [],
            })));
        }
        let cancelled_token = self
            .held_deliveries
            .remove(&session_id)
            .map(|delivery| delivery.token);
        let Some(held) = self.pending.remove(&session_id) else {
            return Ok(encode(json!({
                "started": false,
                "reason": "noPending",
                "sessionId": session_id,
                "deliveryId": null,
                "mode": null,
                "text": null,
                "cancelledToken": cancelled_token,
                "pendingPrompt": null,
                "delivering": false,
                "logs": [],
            })));
        };
        let delivery_id = self.next_uuid();
        let text = held.text.clone();
        self.in_flight.insert(
            session_id.clone(),
            InFlightDelivery {
                delivery_id: delivery_id.clone(),
                session_id: session_id.clone(),
                held,
                mode,
                manual: true,
                auto_token: None,
                attempt_index: 0,
                host_id: input.host_id,
                started_at_ms: now_ms,
            },
        );
        self.delivering.insert(session_id.clone());
        Ok(encode(json!({
            "started": true,
            "reason": null,
            "sessionId": session_id,
            "deliveryId": delivery_id,
            "mode": mode.as_str(),
            "text": text,
            "cancelledToken": cancelled_token,
            "pendingPrompt": null,
            "delivering": true,
            "logs": [],
        })))
    }

    /// Finish a manual send after the shell's `sendPrompt` returns.
    ///
    /// Input: `{sessionId, deliveryId, accepted, hostId?}`. A refusal restores
    /// the prompt (in front of anything typed during the flight) and now stalls
    /// automatic redelivery, matching `sendPendingPrompt`. A host switch drops
    /// the prompt without restoring or drawing a bubble.
    pub fn manual_delivery_finish_json(
        &mut self,
        input_json: &str,
        now_ms: i64,
    ) -> Result<String, String> {
        let input: ManualFinishInput = decode(input_json)?;
        let session_id = input.session_id;
        let Some(in_flight) = self.in_flight.get(&session_id) else {
            return Ok(self.stale_manual_finish(&session_id, input.accepted));
        };
        if in_flight.delivery_id != input.delivery_id || !in_flight.manual {
            return Ok(self.stale_manual_finish(&session_id, input.accepted));
        }
        let in_flight = self
            .in_flight
            .remove(&session_id)
            .expect("checked in-flight entry");
        self.delivering.remove(&session_id);
        if in_flight.host_id != input.host_id {
            if !input.accepted {
                // `sendPendingPrompt` stalls after any false return from
                // `deliverHeldPrompt`, including a host-switch drop.
                if let Some(held) = self.pending.get_mut(&session_id) {
                    held.stall();
                }
            }
            let log = format!(
                "held prompt for {session_id} finished after its computer was left; dropped"
            );
            return Ok(encode(json!({
                "outcome": "droppedAfterHostSwitch",
                "accepted": input.accepted,
                "sessionId": session_id,
                "pendingPrompt": self.pending_value(&session_id),
                "deliveredPrompt": self.delivered_value(&session_id),
                "delivering": self.delivering.contains(&session_id),
                "logs": [log],
            })));
        }
        if input.accepted {
            let delivered = DeliveredPrompt {
                id: self.next_uuid(),
                session_id: session_id.clone(),
                text: in_flight.held.text,
                delivered_at_ms: now_ms,
            };
            let delivered_value = delivered.to_json();
            self.delivered.insert(session_id.clone(), delivered);
            let log = format!(
                "held prompt for {session_id} sent ({})",
                in_flight.mode.as_str()
            );
            Ok(encode(json!({
                "outcome": "delivered",
                "accepted": true,
                "sessionId": session_id,
                "pendingPrompt": self.pending_value(&session_id),
                "deliveredPrompt": delivered_value,
                "delivering": self.delivering.contains(&session_id),
                "logs": [log],
            })))
        } else {
            self.restore_pending(in_flight.held, now_ms);
            if let Some(held) = self.pending.get_mut(&session_id) {
                held.stall();
            }
            let log = format!("held prompt for {session_id} was refused; it stays in the bar");
            Ok(encode(json!({
                "outcome": "refusedRestored",
                "accepted": false,
                "sessionId": session_id,
                "pendingPrompt": self.pending_value(&session_id),
                "deliveredPrompt": self.delivered_value(&session_id),
                "delivering": self.delivering.contains(&session_id),
                "logs": [log],
            })))
        }
    }

    fn stale_manual_finish(&mut self, session_id: &str, accepted: bool) -> String {
        if !accepted {
            // Mirror `sendPendingPrompt`'s unconditional stall on a false result.
            if let Some(held) = self.pending.get_mut(session_id) {
                held.stall();
            }
        }
        encode(json!({
            "outcome": "stale",
            "accepted": accepted,
            "sessionId": session_id,
            "pendingPrompt": self.pending_value(session_id),
            "deliveredPrompt": self.delivered_value(session_id),
            "delivering": self.delivering.contains(session_id),
            "logs": [],
        }))
    }

    // MARK: - Automatic delivery

    /// Next step of `AppModel.runHeldDelivery(for:)`.
    ///
    /// Input: `{sessionId, token, row?: {running}, hostId?}`. Returns one of:
    /// - `{action:"deliver", deliveryId, text, mode:"queue", attempt, ...}`:
    ///   the shell awaits `sendPrompt` and calls
    ///   [`Self::automatic_delivery_finish_json`].
    /// - `{action:"sleep", delayMs, nextAttemptAtMs, attempt}`: the shell
    ///   sleeps and calls this method again (early wake returns the remaining
    ///   delay while `now_ms < nextAttemptAtMs`).
    /// - `{action:"stop", reason}`: the task exits; no network call.
    pub fn automatic_delivery_step_json(
        &mut self,
        input_json: &str,
        now_ms: i64,
    ) -> Result<String, String> {
        let input: AutoStepInput = decode(input_json)?;
        let session_id = input.session_id;
        let Some(delivery) = self.held_deliveries.get(&session_id) else {
            return Ok(encode(json!({
                "action": "stop",
                "reason": "cancelled",
                "sessionId": session_id,
                "logs": [],
            })));
        };
        if delivery.token != input.token {
            return Ok(encode(json!({
                "action": "stop",
                "reason": "cancelled",
                "sessionId": session_id,
                "logs": [],
            })));
        }
        if !self.pending.contains_key(&session_id) {
            self.held_deliveries.remove(&session_id);
            return Ok(encode(json!({
                "action": "stop",
                "reason": "noPending",
                "sessionId": session_id,
                "logs": [],
            })));
        }
        match &input.row {
            Some(row) if !row.running => {}
            Some(_) => {
                self.held_deliveries.remove(&session_id);
                return Ok(encode(json!({
                    "action": "stop",
                    "reason": "turnRunning",
                    "sessionId": session_id,
                    "logs": [],
                })));
            }
            None => {
                self.held_deliveries.remove(&session_id);
                return Ok(encode(json!({
                    "action": "stop",
                    "reason": "noRow",
                    "sessionId": session_id,
                    "logs": [],
                })));
            }
        }
        let next_attempt_at_ms = self
            .held_deliveries
            .get(&session_id)
            .and_then(|delivery| delivery.next_attempt_at_ms);
        if let Some(at) = next_attempt_at_ms {
            if now_ms < at {
                let attempts_started = self
                    .held_deliveries
                    .get(&session_id)
                    .map(|delivery| delivery.attempts_started)
                    .unwrap_or(0);
                return Ok(encode(json!({
                    "action": "sleep",
                    "reason": null,
                    "sessionId": session_id,
                    "delayMs": at - now_ms,
                    "nextAttemptAtMs": at,
                    "attemptsStarted": attempts_started,
                    "logs": [],
                })));
            }
        }
        if self.delivering.contains(&session_id) {
            // `deliverHeldPrompt` would return false without consuming the
            // pending prompt; the loop still counts the attempt.
            let attempt_index = self
                .held_deliveries
                .get(&session_id)
                .map(|delivery| delivery.attempts_started)
                .unwrap_or(0);
            let next_attempts = attempt_index + 1;
            if let Some(delivery) = self.held_deliveries.get_mut(&session_id) {
                delivery.attempts_started = next_attempts;
            }
            if next_attempts >= HELD_DELIVERY_ATTEMPTS {
                self.held_deliveries.remove(&session_id);
                if let Some(held) = self.pending.get_mut(&session_id) {
                    held.stall();
                }
                let log = format!(
                    "held prompt for {session_id} could not be sent automatically; it stays in the bar"
                );
                return Ok(encode(json!({
                    "action": "stop",
                    "reason": "stalled",
                    "sessionId": session_id,
                    "pendingPrompt": self.pending_value(&session_id),
                    "logs": [log],
                })));
            }
            let delay = HELD_DELIVERY_RETRY_DELAYS_MS[attempt_index as usize];
            let at = now_ms + delay;
            if let Some(delivery) = self.held_deliveries.get_mut(&session_id) {
                delivery.next_attempt_at_ms = Some(at);
            }
            return Ok(encode(json!({
                "action": "sleep",
                "reason": null,
                "sessionId": session_id,
                "delayMs": delay,
                "nextAttemptAtMs": at,
                "attemptsStarted": next_attempts,
                "logs": [],
            })));
        }
        let attempts_started = self
            .held_deliveries
            .get(&session_id)
            .map(|delivery| delivery.attempts_started)
            .unwrap_or(0);
        if attempts_started >= HELD_DELIVERY_ATTEMPTS {
            self.held_deliveries.remove(&session_id);
            if let Some(held) = self.pending.get_mut(&session_id) {
                held.stall();
            }
            let log = format!(
                "held prompt for {session_id} could not be sent automatically; it stays in the bar"
            );
            return Ok(encode(json!({
                "action": "stop",
                "reason": "stalled",
                "sessionId": session_id,
                "pendingPrompt": self.pending_value(&session_id),
                "logs": [log],
            })));
        }
        let Some(held) = self.pending.remove(&session_id) else {
            return Ok(encode(json!({
                "action": "stop",
                "reason": "noPending",
                "sessionId": session_id,
                "logs": [],
            })));
        };
        let text = held.text.clone();
        let delivery_id = self.next_uuid();
        self.in_flight.insert(
            session_id.clone(),
            InFlightDelivery {
                delivery_id: delivery_id.clone(),
                session_id: session_id.clone(),
                held,
                mode: PromptMode::Queue,
                manual: false,
                auto_token: Some(input.token.clone()),
                attempt_index: attempts_started,
                host_id: input.host_id,
                started_at_ms: now_ms,
            },
        );
        self.delivering.insert(session_id.clone());
        if let Some(delivery) = self.held_deliveries.get_mut(&session_id) {
            delivery.attempts_started = attempts_started + 1;
            delivery.next_attempt_at_ms = None;
        }
        Ok(encode(json!({
            "action": "deliver",
            "reason": null,
            "sessionId": session_id,
            "token": input.token,
            "deliveryId": delivery_id,
            "text": text,
            "mode": PromptMode::Queue.as_str(),
            "attempt": attempts_started,
            "attemptNumber": attempts_started + 1,
            "maxAttempts": HELD_DELIVERY_ATTEMPTS,
            "logs": [],
        })))
    }

    /// Finish one automatic attempt after the shell's `sendPrompt` returns.
    ///
    /// Input: `{sessionId, deliveryId, accepted, hostId?}`.
    /// - Accepted: records the delivered prompt and clears the task token.
    /// - Refused: restores the prompt and returns `retry:true` with the 2 s or
    ///   4 s delay; after the third refusal it stalls the bar and stops.
    /// - Host switch: drops without restoring or delivering.
    pub fn automatic_delivery_finish_json(
        &mut self,
        input_json: &str,
        now_ms: i64,
    ) -> Result<String, String> {
        let input: AutoFinishInput = decode(input_json)?;
        let session_id = input.session_id;
        let Some(in_flight) = self.in_flight.get(&session_id) else {
            return Ok(self.stale_auto_finish(&session_id, input.accepted));
        };
        if in_flight.delivery_id != input.delivery_id || in_flight.manual {
            return Ok(self.stale_auto_finish(&session_id, input.accepted));
        }
        let in_flight = self
            .in_flight
            .remove(&session_id)
            .expect("checked in-flight entry");
        self.delivering.remove(&session_id);
        if in_flight.host_id != input.host_id {
            if let Some(token) = in_flight.auto_token.as_deref() {
                if self
                    .held_deliveries
                    .get(&session_id)
                    .is_some_and(|delivery| delivery.token == token)
                {
                    self.held_deliveries.remove(&session_id);
                }
            }
            let log = format!(
                "held prompt for {session_id} finished after its computer was left; dropped"
            );
            return Ok(encode(json!({
                "outcome": "droppedAfterHostSwitch",
                "accepted": input.accepted,
                "sessionId": session_id,
                "retry": false,
                "retryAfterMs": null,
                "nextAttemptAtMs": null,
                "attempt": in_flight.attempt_index,
                "maxAttempts": HELD_DELIVERY_ATTEMPTS,
                "pendingPrompt": self.pending_value(&session_id),
                "deliveredPrompt": self.delivered_value(&session_id),
                "logs": [log],
            })));
        }
        if input.accepted {
            let delivered = DeliveredPrompt {
                id: self.next_uuid(),
                session_id: session_id.clone(),
                text: in_flight.held.text,
                delivered_at_ms: now_ms,
            };
            let delivered_value = delivered.to_json();
            self.delivered.insert(session_id.clone(), delivered);
            if let Some(token) = in_flight.auto_token.as_deref() {
                if self
                    .held_deliveries
                    .get(&session_id)
                    .is_some_and(|delivery| delivery.token == token)
                {
                    self.held_deliveries.remove(&session_id);
                }
            }
            let log = format!(
                "held prompt for {session_id} sent ({})",
                PromptMode::Queue.as_str()
            );
            return Ok(encode(json!({
                "outcome": "delivered",
                "accepted": true,
                "sessionId": session_id,
                "retry": false,
                "retryAfterMs": null,
                "nextAttemptAtMs": null,
                "attempt": in_flight.attempt_index,
                "maxAttempts": HELD_DELIVERY_ATTEMPTS,
                "pendingPrompt": self.pending_value(&session_id),
                "deliveredPrompt": delivered_value,
                "logs": [log],
            })));
        }
        let attempt_index = in_flight.attempt_index;
        let auto_token = in_flight.auto_token.clone();
        self.restore_pending(in_flight.held, now_ms);
        let mut logs = vec![format!(
            "held prompt for {session_id} was refused; it stays in the bar"
        )];
        let entry_matches = self
            .held_deliveries
            .get(&session_id)
            .is_some_and(|delivery| Some(delivery.token.as_str()) == auto_token.as_deref());
        if !entry_matches {
            return Ok(encode(json!({
                "outcome": "refusedRestored",
                "accepted": false,
                "sessionId": session_id,
                "retry": false,
                "retryAfterMs": null,
                "nextAttemptAtMs": null,
                "attempt": attempt_index,
                "maxAttempts": HELD_DELIVERY_ATTEMPTS,
                "pendingPrompt": self.pending_value(&session_id),
                "deliveredPrompt": self.delivered_value(&session_id),
                "logs": logs,
            })));
        }
        if attempt_index + 1 < HELD_DELIVERY_ATTEMPTS {
            let delay = HELD_DELIVERY_RETRY_DELAYS_MS[attempt_index as usize];
            let next_at = now_ms + delay;
            if let Some(delivery) = self.held_deliveries.get_mut(&session_id) {
                delivery.next_attempt_at_ms = Some(next_at);
                delivery.attempts_started = attempt_index + 1;
            }
            Ok(encode(json!({
                "outcome": "refusedRestored",
                "accepted": false,
                "sessionId": session_id,
                "retry": true,
                "retryAfterMs": delay,
                "nextAttemptAtMs": next_at,
                "attempt": attempt_index,
                "maxAttempts": HELD_DELIVERY_ATTEMPTS,
                "pendingPrompt": self.pending_value(&session_id),
                "deliveredPrompt": self.delivered_value(&session_id),
                "logs": logs,
            })))
        } else {
            if let Some(held) = self.pending.get_mut(&session_id) {
                held.stall();
            }
            logs.push(format!(
                "held prompt for {session_id} could not be sent automatically; it stays in the bar"
            ));
            self.held_deliveries.remove(&session_id);
            Ok(encode(json!({
                "outcome": "stalled",
                "accepted": false,
                "sessionId": session_id,
                "retry": false,
                "retryAfterMs": null,
                "nextAttemptAtMs": null,
                "attempt": attempt_index,
                "maxAttempts": HELD_DELIVERY_ATTEMPTS,
                "pendingPrompt": self.pending_value(&session_id),
                "deliveredPrompt": self.delivered_value(&session_id),
                "logs": logs,
            })))
        }
    }

    fn stale_auto_finish(&mut self, session_id: &str, accepted: bool) -> String {
        encode(json!({
            "outcome": "stale",
            "accepted": accepted,
            "sessionId": session_id,
            "retry": false,
            "retryAfterMs": null,
            "nextAttemptAtMs": null,
            "attempt": null,
            "maxAttempts": HELD_DELIVERY_ATTEMPTS,
            "pendingPrompt": self.pending_value(session_id),
            "deliveredPrompt": self.delivered_value(session_id),
            "logs": [],
        }))
    }

    // MARK: - Host switch

    /// Clear every held-prompt fact when the app leaves one computer.
    ///
    /// Mirrors the host-switch block in `AppModel`: logs the number of pending
    /// prompts, cancels all automatic deliveries, and empties pending,
    /// delivered, held-delivery and in-flight state. Returns tokens for the
    /// shell to cancel its tasks.
    pub fn clear_for_host_switch_json(&mut self) -> String {
        let dropped_pending_count = self.pending.len();
        let mut cancelled_tokens: Vec<String> = self
            .held_deliveries
            .values()
            .map(|delivery| delivery.token.clone())
            .collect();
        cancelled_tokens.sort();
        let logs = if dropped_pending_count > 0 {
            vec![format!(
                "{dropped_pending_count} held prompt(s) dropped with the computer they were for"
            )]
        } else {
            Vec::new()
        };
        self.pending.clear();
        self.delivered.clear();
        self.held_deliveries.clear();
        self.delivering.clear();
        self.in_flight.clear();
        encode(json!({
            "droppedPendingCount": dropped_pending_count,
            "cancelledTokens": cancelled_tokens,
            "logs": logs,
        }))
    }
}

impl std::fmt::Display for PromptQueueCore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "PromptQueueCore(pending={}, delivered={}, deliveries={})",
            self.pending.len(),
            self.delivered.len(),
            self.held_deliveries.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> PromptQueueCore {
        PromptQueueCore::new()
    }

    fn parse(text: &str) -> Value {
        serde_json::from_str(text).expect("json")
    }

    fn hold(core: &mut PromptQueueCore, session_id: &str, text: &str, now_ms: i64) -> Value {
        parse(
            &core
                .hold_json(
                    &json!({"sessionId": session_id, "text": text}).to_string(),
                    now_ms,
                )
                .expect("hold"),
        )
    }

    fn due(
        core: &mut PromptQueueCore,
        ready: bool,
        connected: bool,
        sessions: &[(&str, bool)],
        now_ms: i64,
    ) -> Value {
        let rows: Vec<Value> = sessions
            .iter()
            .map(|(session_id, running)| json!({"sessionId": session_id, "running": running}))
            .collect();
        let env = json!({"ready": ready, "connected": connected, "sessions": rows});
        parse(&core.due_json(&env.to_string(), now_ms).expect("due"))
    }

    fn begin_manual(
        core: &mut PromptQueueCore,
        session_id: &str,
        mode: Option<&str>,
        host_id: Option<&str>,
        now_ms: i64,
    ) -> Value {
        let mut input = json!({"sessionId": session_id});
        if let Some(mode) = mode {
            input["mode"] = json!(mode);
        }
        if let Some(host_id) = host_id {
            input["hostId"] = json!(host_id);
        }
        parse(
            &core
                .manual_delivery_begin_json(&input.to_string(), now_ms)
                .expect("begin"),
        )
    }

    fn finish_manual(
        core: &mut PromptQueueCore,
        session_id: &str,
        delivery_id: &str,
        accepted: bool,
        host_id: Option<&str>,
        now_ms: i64,
    ) -> Value {
        let mut input = json!({
            "sessionId": session_id,
            "deliveryId": delivery_id,
            "accepted": accepted,
        });
        if let Some(host_id) = host_id {
            input["hostId"] = json!(host_id);
        }
        parse(
            &core
                .manual_delivery_finish_json(&input.to_string(), now_ms)
                .expect("finish manual"),
        )
    }

    fn step_auto(
        core: &mut PromptQueueCore,
        session_id: &str,
        token: &str,
        row: Option<bool>,
        host_id: Option<&str>,
        now_ms: i64,
    ) -> Value {
        let mut input = json!({"sessionId": session_id, "token": token});
        if let Some(running) = row {
            input["row"] = json!({"sessionId": session_id, "running": running});
        }
        if let Some(host_id) = host_id {
            input["hostId"] = json!(host_id);
        }
        parse(
            &core
                .automatic_delivery_step_json(&input.to_string(), now_ms)
                .expect("step"),
        )
    }

    fn finish_auto(
        core: &mut PromptQueueCore,
        session_id: &str,
        delivery_id: &str,
        accepted: bool,
        host_id: Option<&str>,
        now_ms: i64,
    ) -> Value {
        let mut input = json!({
            "sessionId": session_id,
            "deliveryId": delivery_id,
            "accepted": accepted,
        });
        if let Some(host_id) = host_id {
            input["hostId"] = json!(host_id);
        }
        parse(
            &core
                .automatic_delivery_finish_json(&input.to_string(), now_ms)
                .expect("finish auto"),
        )
    }

    fn is_uuid_like(value: &str) -> bool {
        let bytes = value.as_bytes();
        if bytes.len() != 36 {
            return false;
        }
        for (index, byte) in bytes.iter().enumerate() {
            if matches!(index, 8 | 13 | 18 | 23) {
                if *byte != b'-' {
                    return false;
                }
            } else if !byte.is_ascii_hexdigit() {
                return false;
            }
        }
        true
    }

    fn assert_pending_shape(prompt: &Value) -> (String, String, String, bool) {
        let object = prompt.as_object().expect("pending object");
        assert_eq!(object.len(), 4);
        let id = object["id"].as_str().expect("id").to_string();
        assert!(is_uuid_like(&id), "uuid-like id: {id}");
        let session_id = object["sessionId"].as_str().expect("sessionId").to_string();
        let text = object["text"].as_str().expect("text").to_string();
        let stalled = object["automaticDeliveryStalled"]
            .as_bool()
            .expect("stalled");
        (id, session_id, text, stalled)
    }

    #[test]
    fn hold_trims_and_rejects_empty_or_historical() {
        let mut core = core();
        let empty = hold(&mut core, "s1", " \n\t ", 10);
        assert_eq!(empty["held"], false);
        assert_eq!(empty["reason"], "empty");
        assert!(empty["pendingPrompt"].is_null());
        assert_eq!(empty["logs"], json!([]));
        assert!(!core.has_pending());

        let held = hold(&mut core, "s1", "  hello  ", 11);
        assert_eq!(held["held"], true);
        assert_eq!(held["created"], true);
        let (id, session_id, text, stalled) = assert_pending_shape(&held["pendingPrompt"]);
        assert_eq!(session_id, "s1");
        assert_eq!(text, "hello");
        assert!(!stalled);
        assert_eq!(
            held["logs"],
            json!(["held a prompt for s1 until its turn ends"])
        );
        assert_eq!(
            parse(&core.pending_prompt_json("s1")),
            held["pendingPrompt"]
        );
        assert_eq!(core.pending_count(), 1);
        assert!(core.has_pending());
        assert!(is_uuid_like(&id));

        let historical = parse(
            &core
                .hold_json(
                    &json!({"sessionId": "s2", "text": "later", "historical": true}).to_string(),
                    12,
                )
                .unwrap(),
        );
        assert_eq!(historical["held"], false);
        assert_eq!(historical["reason"], "historical");
        assert!(core.pending_prompt_json("s2") == "null");

        let historical_existing = parse(
            &core
                .hold_json(
                    &json!({"sessionId": "s1", "text": "more", "historical": true}).to_string(),
                    13,
                )
                .unwrap(),
        );
        assert_eq!(historical_existing["held"], false);
        assert_eq!(historical_existing["reason"], "historical");
        let current = parse(&core.pending_prompt_json("s1"));
        let (same_id, _, same_text, _) = assert_pending_shape(&current);
        assert_eq!(same_id, id);
        assert_eq!(same_text, "hello");
    }

    #[test]
    fn hold_appends_to_existing_preserving_id_and_stalled_flag() {
        let mut core = core();
        let first = hold(&mut core, "s1", "first", 100);
        let id = first["pendingPrompt"]["id"].as_str().unwrap().to_string();
        let second = hold(&mut core, "s1", "  second\nline ", 200);
        assert_eq!(second["held"], true);
        assert_eq!(second["created"], false);
        let (same_id, _, text, stalled) = assert_pending_shape(&second["pendingPrompt"]);
        assert_eq!(same_id, id);
        assert_eq!(text, "first\nsecond\nline");
        assert!(!stalled);
        assert_eq!(
            second["logs"],
            json!(["held another prompt for s1 until its turn ends"])
        );
        let snapshot = parse(&core.snapshot_json());
        assert_eq!(snapshot["pendingTimings"]["s1"]["heldAtMs"], 100);
        assert_eq!(snapshot["pendingTimings"]["s1"]["updatedAtMs"], 200);

        // Stall the bar through a refused manual send, then append again.
        let begun = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 300);
        let delivery_id = begun["deliveryId"].as_str().unwrap();
        let refused = finish_manual(&mut core, "s1", delivery_id, false, Some("h1"), 310);
        assert_eq!(refused["pendingPrompt"]["automaticDeliveryStalled"], true);
        let third = hold(&mut core, "s1", "third", 400);
        assert_eq!(third["created"], false);
        let (stalled_id, _, stalled_text, stalled) = assert_pending_shape(&third["pendingPrompt"]);
        assert_eq!(stalled_id, id);
        assert_eq!(stalled_text, "first\nsecond\nline\nthird");
        assert!(stalled);
        assert_eq!(core.pending_count(), 1);
    }

    #[test]
    fn multiple_sessions_keep_independent_bars_and_queries() {
        let mut core = core();
        let held_s2 = hold(&mut core, "s2", "two", 10);
        let held_s1 = hold(&mut core, "s1", "one", 20);
        assert_ne!(
            held_s1["pendingPrompt"]["id"],
            held_s2["pendingPrompt"]["id"]
        );
        let all = parse(&core.pending_prompts_json());
        assert_eq!(all.as_object().unwrap().len(), 2);
        assert_eq!(all["s1"], held_s1["pendingPrompt"]);
        assert_eq!(all["s2"], held_s2["pendingPrompt"]);
        assert_eq!(core.pending_prompt_json("missing"), "null");
        assert_eq!(core.pending_count(), 2);
        assert!(core.has_pending());

        let snapshot = parse(&core.snapshot_json());
        assert_eq!(snapshot["pendingCount"], 2);
        assert_eq!(snapshot["pendingPrompts"]["s1"], held_s1["pendingPrompt"]);
        assert_eq!(snapshot["deliveredCount"], 0);
        assert_eq!(snapshot["heldDeliveryCount"], 0);
        assert_eq!(snapshot["pendingTimings"]["s1"]["heldAtMs"], 20);
        assert_eq!(snapshot["pendingTimings"]["s2"]["heldAtMs"], 10);
    }

    #[test]
    fn take_returns_prompt_and_missing_take_is_null() {
        let mut core = core();
        let held = hold(&mut core, "s1", "draft", 10);
        let taken = parse(&core.take_json("s1"));
        assert_eq!(taken["taken"], held["pendingPrompt"]);
        assert!(taken["cancelledToken"].is_null());
        assert!(taken["pendingPrompt"].is_null());
        assert_eq!(
            taken["logs"],
            json!(["held prompt for s1 taken back to the field"])
        );
        assert!(!core.has_pending());
        assert_eq!(core.pending_prompt_json("s1"), "null");

        let missing = parse(&core.take_json("s1"));
        assert!(missing["taken"].is_null());
        assert!(missing["cancelledToken"].is_null());
        assert_eq!(missing["logs"], json!([]));
    }

    #[test]
    fn discard_removes_only_when_present() {
        let mut core = core();
        let missing = parse(&core.discard_json("s1"));
        assert_eq!(missing["discarded"], false);
        assert!(missing["cancelledToken"].is_null());
        assert_eq!(missing["logs"], json!([]));

        let first = hold(&mut core, "s1", "throw away", 10);
        let first_id = first["pendingPrompt"]["id"].as_str().unwrap().to_string();
        let discarded = parse(&core.discard_json("s1"));
        assert_eq!(discarded["discarded"], true);
        assert!(discarded["pendingPrompt"].is_null());
        assert_eq!(discarded["logs"], json!(["held prompt for s1 discarded"]));
        assert!(!core.has_pending());
        let next = hold(&mut core, "s1", "new", 20);
        assert_ne!(next["pendingPrompt"]["id"].as_str().unwrap(), first_id);
    }

    #[test]
    fn acknowledge_delivered_requires_matching_latest_id() {
        let mut core = core();
        hold(&mut core, "s1", "one", 1);
        let begun = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 2);
        let delivered = finish_manual(
            &mut core,
            "s1",
            begun["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            3,
        );
        let prompt = &delivered["deliveredPrompt"];
        assert_eq!(prompt.as_object().unwrap().len(), 3);
        assert!(is_uuid_like(prompt["id"].as_str().unwrap()));
        assert_eq!(prompt["sessionId"], "s1");
        assert_eq!(prompt["text"], "one");
        assert_eq!(parse(&core.delivered_prompt_json("s1")), *prompt);
        let delivered_id = prompt["id"].as_str().unwrap().to_string();

        let wrong = parse(
            &core
                .acknowledge_delivered_json(&json!({"sessionId": "s1", "id": "other"}).to_string())
                .unwrap(),
        );
        assert_eq!(wrong["acknowledged"], false);
        assert_eq!(wrong["deliveredPrompt"], *prompt);

        let acked = parse(
            &core
                .acknowledge_delivered_json(
                    &json!({"sessionId": "s1", "id": delivered_id, "text": "ignored"}).to_string(),
                )
                .unwrap(),
        );
        assert_eq!(acked["acknowledged"], true);
        assert!(acked["deliveredPrompt"].is_null());
        assert_eq!(core.delivered_prompt_json("s1"), "null");

        // A second delivery overwrites the first; acknowledging the old id is ignored.
        hold(&mut core, "s1", "two", 10);
        let begun = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 11);
        let second = finish_manual(
            &mut core,
            "s1",
            begun["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            12,
        );
        let second_id = second["deliveredPrompt"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_ne!(second_id, delivered_id);
        let old = parse(
            &core
                .acknowledge_delivered_json(
                    &json!({"sessionId": "s1", "id": delivered_id}).to_string(),
                )
                .unwrap(),
        );
        assert_eq!(old["acknowledged"], false);
        assert_eq!(old["deliveredPrompt"], second["deliveredPrompt"]);
        let snapshot = parse(&core.snapshot_json());
        assert_eq!(snapshot["deliveredTimings"]["s1"]["deliveredAtMs"], 12);
        let all = parse(&core.delivered_prompts_json());
        assert_eq!(all["s1"], second["deliveredPrompt"]);
    }

    #[test]
    fn manual_refusal_restores_and_stalls_then_manual_retry_works() {
        let mut core = core();
        hold(&mut core, "s1", "  original ", 10);
        let begun = begin_manual(&mut core, "s1", Some("steer"), Some("h1"), 20);
        assert_eq!(begun["started"], true);
        assert_eq!(begun["mode"], "steer");
        assert_eq!(begun["text"], "original");
        assert_eq!(begun["deliveryId"].as_str().map(is_uuid_like), Some(true));
        assert!(begun["cancelledToken"].is_null());
        assert_eq!(core.pending_prompt_json("s1"), "null");
        assert_eq!(
            parse(&core.snapshot_json())["deliveringHeldPrompts"],
            json!(["s1"])
        );

        let refused = finish_manual(
            &mut core,
            "s1",
            begun["deliveryId"].as_str().unwrap(),
            false,
            Some("h1"),
            30,
        );
        assert_eq!(refused["outcome"], "refusedRestored");
        assert_eq!(refused["accepted"], false);
        let (_, _, text, stalled) = assert_pending_shape(&refused["pendingPrompt"]);
        assert_eq!(text, "original");
        assert!(stalled);
        assert!(refused["deliveredPrompt"].is_null());
        assert_eq!(
            refused["logs"],
            json!(["held prompt for s1 was refused; it stays in the bar"])
        );
        assert_eq!(
            parse(&core.snapshot_json())["deliveringHeldPrompts"],
            json!([])
        );

        let retry = begin_manual(&mut core, "s1", None, Some("h1"), 40);
        assert_eq!(retry["started"], true);
        assert_eq!(retry["mode"], "queue");
        let delivered = finish_manual(
            &mut core,
            "s1",
            retry["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            50,
        );
        assert_eq!(delivered["outcome"], "delivered");
        assert_eq!(delivered["accepted"], true);
        assert_eq!(delivered["deliveredPrompt"]["text"], "original");
        assert_eq!(
            delivered["logs"],
            json!(["held prompt for s1 sent (queue)"])
        );
        assert!(delivered["pendingPrompt"].is_null());
    }

    #[test]
    fn refused_manual_send_prepends_to_text_typed_during_flight() {
        let mut core = core();
        hold(&mut core, "s1", "first", 1);
        let begun = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 2);
        let during = hold(&mut core, "s1", "typed later", 3);
        let during_id = during["pendingPrompt"]["id"].as_str().unwrap().to_string();
        let refused = finish_manual(
            &mut core,
            "s1",
            begun["deliveryId"].as_str().unwrap(),
            false,
            Some("h1"),
            4,
        );
        assert_eq!(refused["outcome"], "refusedRestored");
        let (id, _, text, stalled) = assert_pending_shape(&refused["pendingPrompt"]);
        assert_eq!(id, during_id);
        assert_eq!(text, "first\ntyped later");
        assert!(stalled);
    }

    #[test]
    fn accepted_manual_send_keeps_new_prompt_typed_during_flight() {
        let mut core = core();
        hold(&mut core, "s1", "first", 1);
        let begun = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 2);
        let during = hold(&mut core, "s1", "next", 3);
        let during_id = during["pendingPrompt"]["id"].as_str().unwrap().to_string();
        let accepted = finish_manual(
            &mut core,
            "s1",
            begun["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            4,
        );
        assert_eq!(accepted["outcome"], "delivered");
        assert_eq!(accepted["deliveredPrompt"]["text"], "first");
        let (id, _, text, stalled) = assert_pending_shape(&accepted["pendingPrompt"]);
        assert_eq!(id, during_id);
        assert_eq!(text, "next");
        assert!(!stalled);
    }

    #[test]
    fn manual_busy_guard_precedes_cancel_and_has_no_pending_path() {
        let mut core = core();
        let none = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 1);
        assert_eq!(none["started"], false);
        assert_eq!(none["reason"], "noPending");
        assert!(none["cancelledToken"].is_null());

        hold(&mut core, "s1", "one", 2);
        let begun = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 3);
        let busy = begin_manual(&mut core, "s1", Some("steer"), Some("h1"), 4);
        assert_eq!(busy["started"], false);
        assert_eq!(busy["reason"], "busy");
        assert!(busy["cancelledToken"].is_null());
        assert_eq!(busy["delivering"], true);

        let finished = finish_manual(
            &mut core,
            "s1",
            begun["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            5,
        );
        assert_eq!(finished["outcome"], "delivered");
        let after = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 6);
        assert_eq!(after["reason"], "noPending");
    }

    #[test]
    fn manual_busy_during_automatic_in_flight_leaves_auto_token_alone() {
        let mut core = core();
        hold(&mut core, "s1", "auto", 1);
        let starts = due(&mut core, true, true, &[("s1", false)], 2);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 3);
        assert_eq!(deliver["action"], "deliver");

        let busy = begin_manual(&mut core, "s1", Some("steer"), Some("h1"), 4);
        assert_eq!(busy["started"], false);
        assert_eq!(busy["reason"], "busy");
        assert!(busy["cancelledToken"].is_null());
        assert_eq!(core.held_delivery_count(), 1);

        let finished = finish_auto(
            &mut core,
            "s1",
            deliver["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            5,
        );
        assert_eq!(finished["outcome"], "delivered");
        assert_eq!(core.held_delivery_count(), 0);
    }

    #[test]
    fn manual_mode_validation_and_default() {
        let mut core = core();
        let invalid = core.manual_delivery_begin_json(
            &json!({"sessionId": "s1", "mode": "bogus"}).to_string(),
            1,
        );
        assert_eq!(invalid, Err("badPayload".to_string()));
        hold(&mut core, "s1", "text", 2);
        let started = begin_manual(&mut core, "s1", None, None, 3);
        assert_eq!(started["started"], true);
        assert_eq!(started["mode"], "queue");
    }

    #[test]
    fn manual_host_switch_drops_without_restore_or_delivery() {
        let mut core = core();
        hold(&mut core, "s1", "old", 1);
        let begun = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 2);
        let dropped = finish_manual(
            &mut core,
            "s1",
            begun["deliveryId"].as_str().unwrap(),
            false,
            Some("h2"),
            3,
        );
        assert_eq!(dropped["outcome"], "droppedAfterHostSwitch");
        assert_eq!(dropped["accepted"], false);
        assert!(dropped["pendingPrompt"].is_null());
        assert!(dropped["deliveredPrompt"].is_null());
        assert_eq!(
            dropped["logs"],
            json!(["held prompt for s1 finished after its computer was left; dropped"])
        );

        hold(&mut core, "s2", "accepted", 4);
        let begun = begin_manual(&mut core, "s2", Some("queue"), Some("h1"), 5);
        let dropped = finish_manual(
            &mut core,
            "s2",
            begun["deliveryId"].as_str().unwrap(),
            true,
            Some("h2"),
            6,
        );
        assert_eq!(dropped["outcome"], "droppedAfterHostSwitch");
        assert_eq!(dropped["accepted"], true);
        assert!(dropped["deliveredPrompt"].is_null());
    }

    #[test]
    fn host_changed_manual_failure_stalls_prompt_typed_for_new_computer() {
        let mut core = core();
        hold(&mut core, "s1", "old", 1);
        let begun = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 2);
        let during = hold(&mut core, "s1", "new host draft", 3);
        let during_id = during["pendingPrompt"]["id"].as_str().unwrap();
        let dropped = finish_manual(
            &mut core,
            "s1",
            begun["deliveryId"].as_str().unwrap(),
            false,
            Some("h2"),
            4,
        );
        assert_eq!(dropped["outcome"], "droppedAfterHostSwitch");
        let (id, _, text, stalled) = assert_pending_shape(&dropped["pendingPrompt"]);
        assert_eq!(id, during_id);
        assert_eq!(text, "new host draft");
        assert!(stalled);
    }

    #[test]
    fn due_respects_readiness_connection_running_rows_stall_and_delivering() {
        let mut core = core();
        hold(&mut core, "s1", "one", 1);
        hold(&mut core, "s2", "two", 2);
        hold(&mut core, "s3", "three", 3);
        hold(&mut core, "s4", "four", 4);

        assert_eq!(
            due(&mut core, false, true, &[("s1", false)], 5)["starts"],
            json!([])
        );
        assert_eq!(
            due(&mut core, true, false, &[("s1", false)], 5)["starts"],
            json!([])
        );
        let first = due(&mut core, true, true, &[("s1", false), ("s2", true)], 10);
        let starts = first["starts"].as_array().unwrap();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0]["sessionId"], "s1");
        assert_eq!(starts[0]["maxAttempts"], 3);
        assert_eq!(starts[0]["startedAtMs"], 10);
        assert!(is_uuid_like(starts[0]["token"].as_str().unwrap()));
        assert_eq!(core.held_delivery_count(), 1);

        // Already tracked by a held delivery: no second start.
        let second = due(
            &mut core,
            true,
            true,
            &[("s1", false), ("s2", false), ("s3", false), ("s4", false)],
            11,
        );
        let starts = second["starts"].as_array().unwrap();
        let ids: Vec<&str> = starts
            .iter()
            .map(|start| start["sessionId"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["s2", "s3", "s4"]);
        assert_eq!(core.held_delivery_count(), 4);

        // Stalled bar is never started automatically.
        let mut stalled_core = PromptQueueCore::new();
        hold(&mut stalled_core, "s5", "stalled", 1);
        let begun = begin_manual(&mut stalled_core, "s5", Some("queue"), None, 2);
        finish_manual(
            &mut stalled_core,
            "s5",
            begun["deliveryId"].as_str().unwrap(),
            false,
            None,
            3,
        );
        let starts = due(&mut stalled_core, true, true, &[("s5", false)], 4)["starts"].clone();
        assert_eq!(starts, json!([]));
        assert_eq!(
            parse(&stalled_core.snapshot_json())["pendingPrompts"]["s5"]
                ["automaticDeliveryStalled"],
            true
        );

        // Delivering session with a fresh pending bar typed mid-flight is skipped.
        let mut busy_core = PromptQueueCore::new();
        hold(&mut busy_core, "s6", "first", 1);
        let begun = begin_manual(&mut busy_core, "s6", Some("queue"), None, 2);
        hold(&mut busy_core, "s6", "second", 3);
        let starts = due(&mut busy_core, true, true, &[("s6", false)], 4)["starts"].clone();
        assert_eq!(starts, json!([]));
        finish_manual(
            &mut busy_core,
            "s6",
            begun["deliveryId"].as_str().unwrap(),
            true,
            None,
            5,
        );
        let starts = due(&mut busy_core, true, true, &[("s6", false)], 6)["starts"].clone();
        assert_eq!(starts.as_array().unwrap().len(), 1);
    }

    #[test]
    fn automatic_delivery_three_attempts_backoff_then_stalls() {
        let mut core = core();
        hold(&mut core, "s1", "auto", 1_000);
        let starts = due(&mut core, true, true, &[("s1", false)], 1_000);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let snapshot = parse(&core.snapshot_json());
        assert_eq!(snapshot["heldDeliveries"]["s1"]["token"], token);
        assert_eq!(snapshot["heldDeliveries"]["s1"]["attemptsStarted"], 0);
        assert_eq!(snapshot["heldDeliveries"]["s1"]["maxAttempts"], 3);
        assert!(snapshot["heldDeliveries"]["s1"]["nextAttemptAtMs"].is_null());
        assert_eq!(snapshot["heldDeliveries"]["s1"]["startedAtMs"], 1_000);

        // Attempt 0.
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 1_000);
        assert_eq!(deliver["action"], "deliver");
        assert_eq!(deliver["text"], "auto");
        assert_eq!(deliver["mode"], "queue");
        assert_eq!(deliver["attempt"], 0);
        assert_eq!(deliver["attemptNumber"], 1);
        assert_eq!(deliver["maxAttempts"], 3);
        let delivery_id = deliver["deliveryId"].as_str().unwrap().to_string();
        assert_eq!(core.pending_prompt_json("s1"), "null");
        assert_eq!(
            parse(&core.snapshot_json())["heldDeliveries"]["s1"]["attemptsStarted"],
            1
        );

        let refused0 = finish_auto(&mut core, "s1", &delivery_id, false, Some("h1"), 1_000);
        assert_eq!(refused0["outcome"], "refusedRestored");
        assert_eq!(refused0["retry"], true);
        assert_eq!(refused0["retryAfterMs"], 2_000);
        assert_eq!(refused0["nextAttemptAtMs"], 3_000);
        assert_eq!(refused0["attempt"], 0);
        assert_eq!(refused0["pendingPrompt"]["text"], "auto");
        assert_eq!(refused0["pendingPrompt"]["automaticDeliveryStalled"], false);
        assert_eq!(
            refused0["logs"],
            json!(["held prompt for s1 was refused; it stays in the bar"])
        );

        // Early wake returns the remaining delay and does not send.
        let early = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 2_500);
        assert_eq!(early["action"], "sleep");
        assert_eq!(early["delayMs"], 500);
        assert_eq!(early["nextAttemptAtMs"], 3_000);
        assert_ne!(core.pending_prompt_json("s1"), "null");

        // Attempt 1 at the due instant.
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 3_000);
        assert_eq!(deliver["action"], "deliver");
        assert_eq!(deliver["attempt"], 1);
        let delivery_id = deliver["deliveryId"].as_str().unwrap().to_string();
        let refused1 = finish_auto(&mut core, "s1", &delivery_id, false, Some("h1"), 3_500);
        assert_eq!(refused1["outcome"], "refusedRestored");
        assert_eq!(refused1["retry"], true);
        assert_eq!(refused1["retryAfterMs"], 4_000);
        assert_eq!(refused1["nextAttemptAtMs"], 7_500);
        assert_eq!(refused1["attempt"], 1);
        assert_eq!(refused1["pendingPrompt"]["automaticDeliveryStalled"], false);

        let early = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 7_000);
        assert_eq!(early["action"], "sleep");
        assert_eq!(early["delayMs"], 500);

        // Attempt 2 fails: stall and clear the task token.
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 7_500);
        assert_eq!(deliver["action"], "deliver");
        assert_eq!(deliver["attempt"], 2);
        let delivery_id = deliver["deliveryId"].as_str().unwrap().to_string();
        let stalled = finish_auto(&mut core, "s1", &delivery_id, false, Some("h1"), 8_000);
        assert_eq!(stalled["outcome"], "stalled");
        assert_eq!(stalled["retry"], false);
        assert!(stalled["retryAfterMs"].is_null());
        assert_eq!(stalled["attempt"], 2);
        assert_eq!(stalled["pendingPrompt"]["automaticDeliveryStalled"], true);
        assert_eq!(
            stalled["logs"],
            json!([
                "held prompt for s1 was refused; it stays in the bar",
                "held prompt for s1 could not be sent automatically; it stays in the bar"
            ])
        );
        assert_eq!(core.held_delivery_count(), 0);
        assert_eq!(
            parse(&core.snapshot_json())["deliveringHeldPrompts"],
            json!([])
        );

        // A stalled bar is not restarted automatically, but the send key works.
        let starts = due(&mut core, true, true, &[("s1", false)], 9_000);
        assert_eq!(starts["starts"], json!([]));
        let manual = begin_manual(&mut core, "s1", Some("steer"), Some("h1"), 9_100);
        assert_eq!(manual["started"], true);
        let delivered = finish_manual(
            &mut core,
            "s1",
            manual["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            9_200,
        );
        assert_eq!(delivered["outcome"], "delivered");
        assert_eq!(delivered["deliveredPrompt"]["text"], "auto");
    }

    #[test]
    fn automatic_success_delivers_and_keeps_prompt_typed_during_flight() {
        let mut core = core();
        hold(&mut core, "s1", "first", 1);
        let starts = due(&mut core, true, true, &[("s1", false)], 2);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 3);
        let delivery_id = deliver["deliveryId"].as_str().unwrap().to_string();
        let during = hold(&mut core, "s1", "second", 4);
        let during_id = during["pendingPrompt"]["id"].as_str().unwrap();

        let finished = finish_auto(&mut core, "s1", &delivery_id, true, Some("h1"), 5);
        assert_eq!(finished["outcome"], "delivered");
        assert_eq!(finished["retry"], false);
        assert_eq!(finished["deliveredPrompt"]["text"], "first");
        assert_eq!(finished["deliveredPrompt"]["sessionId"], "s1");
        assert_eq!(finished["pendingPrompt"]["id"], during_id);
        assert_eq!(finished["pendingPrompt"]["text"], "second");
        assert_eq!(finished["logs"], json!(["held prompt for s1 sent (queue)"]));
        assert_eq!(core.held_delivery_count(), 0);
        let snapshot = parse(&core.snapshot_json());
        assert_eq!(snapshot["deliveredTimings"]["s1"]["deliveredAtMs"], 5);
        assert_eq!(snapshot["deliveringHeldPrompts"], json!([]));
        assert_eq!(snapshot["inFlight"], json!({}));

        // Old token is no longer live.
        let stale = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 6);
        assert_eq!(stale["action"], "stop");
        assert_eq!(stale["reason"], "cancelled");
    }

    #[test]
    fn automatic_refusal_prepends_to_prompt_typed_during_flight() {
        let mut core = core();
        hold(&mut core, "s1", "old", 1);
        let starts = due(&mut core, true, true, &[("s1", false)], 2);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 3);
        let delivery_id = deliver["deliveryId"].as_str().unwrap().to_string();
        let during = hold(&mut core, "s1", "new", 4);
        let during_id = during["pendingPrompt"]["id"].as_str().unwrap().to_string();
        let refused = finish_auto(&mut core, "s1", &delivery_id, false, Some("h1"), 5);
        assert_eq!(refused["outcome"], "refusedRestored");
        assert_eq!(refused["retry"], true);
        let (id, _, text, stalled) = assert_pending_shape(&refused["pendingPrompt"]);
        assert_eq!(id, during_id);
        assert_eq!(text, "old\nnew");
        assert!(!stalled);
    }

    #[test]
    fn automatic_stops_without_stall_when_row_running_or_missing() {
        let mut core = core();
        hold(&mut core, "s1", "one", 1);
        let starts = due(&mut core, true, true, &[("s1", false)], 2);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let running = step_auto(&mut core, "s1", &token, Some(true), Some("h1"), 3);
        assert_eq!(running["action"], "stop");
        assert_eq!(running["reason"], "turnRunning");
        assert_eq!(core.held_delivery_count(), 0);
        let pending = parse(&core.pending_prompt_json("s1"));
        assert_eq!(pending["text"], "one");
        assert_eq!(pending["automaticDeliveryStalled"], false);

        let starts = due(&mut core, true, true, &[("s1", true)], 4);
        assert_eq!(starts["starts"], json!([]));
        let starts = due(&mut core, true, true, &[("s1", false)], 5);
        let token2 = starts["starts"][0]["token"].as_str().unwrap().to_string();
        assert_ne!(token, token2);
        let missing = step_auto(&mut core, "s1", &token2, None, Some("h1"), 6);
        assert_eq!(missing["action"], "stop");
        assert_eq!(missing["reason"], "noRow");
        assert_eq!(core.held_delivery_count(), 0);
        assert_eq!(
            parse(&core.pending_prompt_json("s1"))["automaticDeliveryStalled"],
            false
        );

        // A retry that wakes while the row is running again stops quietly too.
        let starts = due(&mut core, true, true, &[("s1", false)], 7);
        let token3 = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s1", &token3, Some(false), Some("h1"), 8);
        let refused = finish_auto(
            &mut core,
            "s1",
            deliver["deliveryId"].as_str().unwrap(),
            false,
            Some("h1"),
            8,
        );
        assert_eq!(refused["retry"], true);
        let stopped = step_auto(&mut core, "s1", &token3, Some(true), Some("h1"), 10_008);
        assert_eq!(stopped["action"], "stop");
        assert_eq!(stopped["reason"], "turnRunning");
        assert_eq!(core.held_delivery_count(), 0);
        assert_eq!(
            parse(&core.pending_prompt_json("s1"))["automaticDeliveryStalled"],
            false
        );
    }

    #[test]
    fn cancel_sleeping_or_in_flight_automatic_delivery() {
        let mut core = core();
        hold(&mut core, "s1", "take me", 1);
        let starts = due(&mut core, true, true, &[("s1", false)], 2);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 3);
        let refused = finish_auto(
            &mut core,
            "s1",
            deliver["deliveryId"].as_str().unwrap(),
            false,
            Some("h1"),
            4,
        );
        assert_eq!(refused["retry"], true);
        let taken = parse(&core.take_json("s1"));
        assert_eq!(taken["taken"]["text"], "take me");
        assert_eq!(taken["cancelledToken"], token);
        assert_eq!(core.held_delivery_count(), 0);
        let late = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 10_000);
        assert_eq!(late["action"], "stop");
        assert_eq!(late["reason"], "cancelled");

        // Discard also cancels a sleeping retry.
        hold(&mut core, "s2", "discard me", 1);
        let starts = due(&mut core, true, true, &[("s2", false)], 2);
        let token2 = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let discard = parse(&core.discard_json("s2"));
        assert_eq!(discard["discarded"], true);
        assert_eq!(discard["cancelledToken"], token2);
        assert_eq!(core.held_delivery_count(), 0);

        // Take/discard during an automatic in-flight send do nothing and leave
        // the task token alive; the finish still delivers.
        hold(&mut core, "s3", "in flight", 1);
        let starts = due(&mut core, true, true, &[("s3", false)], 2);
        let token3 = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s3", &token3, Some(false), Some("h1"), 3);
        let take = parse(&core.take_json("s3"));
        assert!(take["taken"].is_null());
        assert!(take["cancelledToken"].is_null());
        let discard = parse(&core.discard_json("s3"));
        assert_eq!(discard["discarded"], false);
        assert!(discard["cancelledToken"].is_null());
        assert_eq!(core.held_delivery_count(), 1);
        let delivered = finish_auto(
            &mut core,
            "s3",
            deliver["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            4,
        );
        assert_eq!(delivered["outcome"], "delivered");
    }

    #[test]
    fn manual_begin_supersedes_sleeping_automatic_retry() {
        let mut core = core();
        hold(&mut core, "s1", "auto", 1);
        let starts = due(&mut core, true, true, &[("s1", false)], 2);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 3);
        let refused = finish_auto(
            &mut core,
            "s1",
            deliver["deliveryId"].as_str().unwrap(),
            false,
            Some("h1"),
            1_000,
        );
        assert_eq!(refused["nextAttemptAtMs"], 3_000);

        let manual = begin_manual(&mut core, "s1", Some("steer"), Some("h1"), 1_500);
        assert_eq!(manual["started"], true);
        assert_eq!(manual["cancelledToken"], token);
        assert_eq!(manual["text"], "auto");
        assert_eq!(manual["mode"], "steer");
        assert_eq!(core.held_delivery_count(), 0);
        let late = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 3_000);
        assert_eq!(late["action"], "stop");
        assert_eq!(late["reason"], "cancelled");
        let delivered = finish_manual(
            &mut core,
            "s1",
            manual["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            2_000,
        );
        assert_eq!(delivered["outcome"], "delivered");
    }

    #[test]
    fn automatic_host_switch_drops_without_restoring_or_stalling() {
        let mut core = core();
        hold(&mut core, "s1", "one", 1);
        let starts = due(&mut core, true, true, &[("s1", false)], 2);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 3);
        let dropped = finish_auto(
            &mut core,
            "s1",
            deliver["deliveryId"].as_str().unwrap(),
            false,
            Some("h2"),
            4,
        );
        assert_eq!(dropped["outcome"], "droppedAfterHostSwitch");
        assert!(dropped["pendingPrompt"].is_null());
        assert!(dropped["deliveredPrompt"].is_null());
        assert_eq!(dropped["retry"], false);
        assert_eq!(core.held_delivery_count(), 0);
        let late = step_auto(&mut core, "s1", &token, Some(false), Some("h2"), 5);
        assert_eq!(late["action"], "stop");
        assert_eq!(late["reason"], "cancelled");
    }

    #[test]
    fn host_switch_clears_everything_and_returns_tokens_and_log() {
        let mut core = core();
        hold(&mut core, "s1", "pending", 1);
        hold(&mut core, "s2", "delivered", 2);
        let begun = begin_manual(&mut core, "s2", Some("queue"), Some("h1"), 3);
        finish_manual(
            &mut core,
            "s2",
            begun["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            4,
        );
        hold(&mut core, "s3", "sleeping", 5);
        let starts = due(&mut core, true, true, &[("s3", false)], 6);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s3", &token, Some(false), Some("h1"), 7);
        finish_auto(
            &mut core,
            "s3",
            deliver["deliveryId"].as_str().unwrap(),
            false,
            Some("h1"),
            8,
        );
        hold(&mut core, "s4", "in flight", 9);
        let begun = begin_manual(&mut core, "s4", Some("queue"), Some("h1"), 10);

        let cleared = parse(&core.clear_for_host_switch_json());
        assert_eq!(cleared["droppedPendingCount"], 2);
        assert_eq!(cleared["cancelledTokens"], json!([token]));
        assert_eq!(
            cleared["logs"],
            json!(["2 held prompt(s) dropped with the computer they were for"])
        );
        let snapshot = parse(&core.snapshot_json());
        assert_eq!(snapshot["pendingCount"], 0);
        assert_eq!(snapshot["deliveredCount"], 0);
        assert_eq!(snapshot["heldDeliveryCount"], 0);
        assert_eq!(snapshot["pendingPrompts"], json!({}));
        assert_eq!(snapshot["deliveredPrompts"], json!({}));
        assert_eq!(snapshot["heldDeliveries"], json!({}));
        assert_eq!(snapshot["deliveringHeldPrompts"], json!([]));
        assert_eq!(snapshot["inFlight"], json!({}));
        assert!(!core.has_pending());

        // Late finishes from the old computer are stale and never resurrect state.
        let late_auto = finish_auto(
            &mut core,
            "s3",
            deliver["deliveryId"].as_str().unwrap(),
            true,
            Some("h2"),
            11,
        );
        assert_eq!(late_auto["outcome"], "stale");
        assert!(late_auto["deliveredPrompt"].is_null());
        assert!(late_auto["pendingPrompt"].is_null());
        let late_manual = finish_manual(
            &mut core,
            "s4",
            begun["deliveryId"].as_str().unwrap(),
            false,
            Some("h2"),
            12,
        );
        assert_eq!(late_manual["outcome"], "stale");
        assert!(late_manual["pendingPrompt"].is_null());
        assert_eq!(parse(&core.snapshot_json())["pendingCount"], 0);
        assert_eq!(parse(&core.snapshot_json())["deliveredCount"], 0);

        let cleared_empty = parse(&core.clear_for_host_switch_json());
        assert_eq!(cleared_empty["droppedPendingCount"], 0);
        assert_eq!(cleared_empty["cancelledTokens"], json!([]));
        assert_eq!(cleared_empty["logs"], json!([]));
    }

    #[test]
    fn host_switch_during_automatic_inflight_late_finish_is_stale() {
        let mut core = core();
        hold(&mut core, "s1", "auto", 1);
        let starts = due(&mut core, true, true, &[("s1", false)], 2);
        let token = starts["starts"][0]["token"].as_str().unwrap().to_string();
        let deliver = step_auto(&mut core, "s1", &token, Some(false), Some("h1"), 3);
        let cleared = parse(&core.clear_for_host_switch_json());
        assert_eq!(cleared["droppedPendingCount"], 0);
        assert_eq!(cleared["cancelledTokens"], json!([token]));
        let late = finish_auto(
            &mut core,
            "s1",
            deliver["deliveryId"].as_str().unwrap(),
            true,
            Some("h2"),
            4,
        );
        assert_eq!(late["outcome"], "stale");
        assert!(late["deliveredPrompt"].is_null());
        assert!(late["pendingPrompt"].is_null());
    }

    #[test]
    fn stale_finish_with_wrong_delivery_id_does_not_touch_current_delivery() {
        let mut core = core();
        hold(&mut core, "s1", "one", 1);
        let begun = begin_manual(&mut core, "s1", Some("queue"), Some("h1"), 2);
        let wrong = finish_manual(&mut core, "s1", "not-the-id", true, Some("h1"), 3);
        assert_eq!(wrong["outcome"], "stale");
        assert_eq!(wrong["delivering"], true);
        let finished = finish_manual(
            &mut core,
            "s1",
            begun["deliveryId"].as_str().unwrap(),
            true,
            Some("h1"),
            4,
        );
        assert_eq!(finished["outcome"], "delivered");
        let stale_auto = parse(
            &core
                .automatic_delivery_finish_json(
                    &json!({
                        "sessionId": "s1",
                        "deliveryId": begun["deliveryId"],
                        "accepted": false,
                        "hostId": "h1",
                    })
                    .to_string(),
                    5,
                )
                .unwrap(),
        );
        assert_eq!(stale_auto["outcome"], "stale");
        assert_eq!(stale_auto["retry"], false);
    }

    #[test]
    fn snapshot_tracks_timings_and_in_flight_details() {
        let mut core = core();
        hold(&mut core, "s1", "text", 111);
        hold(&mut core, "s1", "more", 222);
        let held_snapshot = parse(&core.snapshot_json());
        assert_eq!(held_snapshot["pendingTimings"]["s1"]["heldAtMs"], 111);
        assert_eq!(held_snapshot["pendingTimings"]["s1"]["updatedAtMs"], 222);
        let begun = begin_manual(&mut core, "s1", Some("steer"), Some("host-a"), 333);
        let delivery_id = begun["deliveryId"].as_str().unwrap();
        let snapshot = parse(&core.snapshot_json());
        assert_eq!(snapshot["deliveringHeldPrompts"], json!(["s1"]));
        assert_eq!(snapshot["inFlight"]["s1"]["deliveryId"], delivery_id);
        assert_eq!(snapshot["inFlight"]["s1"]["text"], "text\nmore");
        assert_eq!(snapshot["inFlight"]["s1"]["mode"], "steer");
        assert_eq!(snapshot["inFlight"]["s1"]["manual"], true);
        assert_eq!(snapshot["inFlight"]["s1"]["attemptIndex"], 0);
        assert_eq!(snapshot["inFlight"]["s1"]["hostId"], "host-a");
        assert_eq!(snapshot["inFlight"]["s1"]["startedAtMs"], 333);
        let finished = finish_manual(&mut core, "s1", delivery_id, true, Some("host-a"), 444);
        assert_eq!(finished["outcome"], "delivered");
        let snapshot = parse(&core.snapshot_json());
        assert_eq!(snapshot["deliveredTimings"]["s1"]["deliveredAtMs"], 444);
        assert_eq!(snapshot["inFlight"], json!({}));
        assert_eq!(snapshot["deliveringHeldPrompts"], json!([]));
    }

    #[test]
    fn malformed_inputs_return_bad_payload() {
        let mut core = core();
        assert_eq!(core.hold_json("not json", 1), Err("badPayload".to_string()));
        assert_eq!(
            core.hold_json(r#"{"sessionId":"s1"}"#, 1),
            Err("badPayload".to_string())
        );
        assert_eq!(
            core.due_json(r#"{"ready":true}"#, 1),
            Err("badPayload".to_string())
        );
        assert_eq!(
            core.manual_delivery_begin_json(r#"{"sessionId":"s1","mode":"bogus"}"#, 1),
            Err("badPayload".to_string())
        );
        assert_eq!(
            core.manual_delivery_finish_json(r#"{"sessionId":"s1"}"#, 1),
            Err("badPayload".to_string())
        );
        assert_eq!(
            core.automatic_delivery_step_json(r#"{"sessionId":"s1"}"#, 1),
            Err("badPayload".to_string())
        );
        assert_eq!(
            core.automatic_delivery_finish_json(r#"{"sessionId":"s1"}"#, 1),
            Err("badPayload".to_string())
        );
        assert_eq!(
            core.acknowledge_delivered_json(r#"{"sessionId":"s1"}"#),
            Err("badPayload".to_string())
        );
    }

    #[test]
    fn id_generation_is_stable_and_continues_after_host_switch() {
        let mut core = core();
        let first = hold(&mut core, "s1", "one", 1);
        let first_id = first["pendingPrompt"]["id"].as_str().unwrap().to_string();
        let cleared = core.clear_for_host_switch_json();
        assert!(parse(&cleared)["logs"].is_array());
        let second = hold(&mut core, "s1", "two", 2);
        let second_id = second["pendingPrompt"]["id"].as_str().unwrap().to_string();
        assert_ne!(first_id, second_id);
        assert!(is_uuid_like(&first_id));
        assert!(is_uuid_like(&second_id));
    }

    #[test]
    fn display_reports_counts() {
        let mut core = core();
        hold(&mut core, "s1", "one", 1);
        assert_eq!(
            core.to_string(),
            "PromptQueueCore(pending=1, delivered=0, deliveries=0)"
        );
    }
}
