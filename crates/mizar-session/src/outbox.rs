//! Pure port of the Swift `SessionOperationOutbox` journal state machine.
//!
//! The Swift actor owns storage and network-independent orchestration. This
//! module owns schema validation, every mutation, every query, and the exact
//! Swift synthesized-Codable JSON shapes. All identities and timestamps come
//! from the command and `now_iso`, so every transition is deterministic.
//!
//! Public entry points:
//! - [`restore_json`] decodes and validates a stored journal (or creates an
//!   empty one) and returns a normalized journal JSON string.
//! - [`apply_json`] applies one command to a journal and always returns an
//!   envelope `{journal, result, error?, errorId?}`.

use serde_json::{json, Map, Value};
use std::collections::HashSet;

const STALE_UNSUBMITTED_INTERVAL: i64 = 24 * 60 * 60;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Restore and validate a stored journal.
///
/// `None` creates a fresh empty schema-v1 journal. `Some(text)` parses and
/// validates the stored JSON, returning `Err("corruptJournal")` when malformed
/// or invalid.
pub fn restore_json(stored: Option<&str>) -> Result<String, String> {
    let journal = match stored {
        None => Journal::fresh(),
        Some(text) => parse_journal(text).map_err(|_| "corruptJournal".to_string())?,
    };
    serde_json::to_string(&journal.to_json()).map_err(|_| "corruptJournal".to_string())
}

/// Apply one command to a journal JSON string.
///
/// Always returns an envelope JSON object. On success `error` and `errorId` are
/// omitted and `result` carries the query/mutation value. On failure `result`
/// is `null`, `error` is a Swift error case name, and `errorId` is present only
/// for `dependencyNotComplete` / `dependencyFailed`. Invalid journal input
/// yields `corruptJournal` with a `null` journal value; unknown or malformed
/// command input yields `badCommand` with the unchanged normalized journal.
pub fn apply_json(journal_json: &str, command_json: &str, now_iso: &str) -> String {
    let journal = match parse_journal(journal_json) {
        Ok(journal) => journal,
        Err(()) => {
            return build_envelope(
                Value::Null,
                Value::Null,
                Some(&OutboxError::new("corruptJournal")),
            )
        }
    };

    let now = match parse_iso8601(now_iso) {
        Some(now) => now,
        None => {
            return build_envelope(
                journal.to_json(),
                Value::Null,
                Some(&OutboxError::new("badCommand")),
            )
        }
    };

    let command = match parse_command(command_json) {
        Ok(command) => command,
        Err(()) => {
            return build_envelope(
                journal.to_json(),
                Value::Null,
                Some(&OutboxError::new("badCommand")),
            )
        }
    };

    match run_command(&journal, command, now) {
        Ok((next, result)) => build_envelope(next.to_json(), result, None),
        Err(error) => {
            let journal_value = match error.committed {
                Some(next) => next.to_json(),
                None => journal.to_json(),
            };
            build_envelope(journal_value, Value::Null, Some(&error.error))
        }
    }
}

// ---------------------------------------------------------------------------
// Errors and envelope
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct OutboxError {
    code: &'static str,
    error_id: Option<String>,
}

impl OutboxError {
    fn new(code: &'static str) -> Self {
        Self {
            code,
            error_id: None,
        }
    }

    fn with_id(code: &'static str, id: String) -> Self {
        Self {
            code,
            error_id: Some(id),
        }
    }
}

struct RunError {
    error: OutboxError,
    /// Some only when the Swift implementation mutates the journal before
    /// throwing (stale-confirmation and settings-dependency-conflict).
    committed: Option<Journal>,
}

impl RunError {
    fn plain(code: &'static str) -> Self {
        Self {
            error: OutboxError::new(code),
            committed: None,
        }
    }

    fn with_id(code: &'static str, id: String) -> Self {
        Self {
            error: OutboxError::with_id(code, id),
            committed: None,
        }
    }

    fn committed(error: OutboxError, journal: Journal) -> Self {
        Self {
            error,
            committed: Some(journal),
        }
    }
}

fn build_envelope(journal: Value, result: Value, error: Option<&OutboxError>) -> String {
    let mut map = Map::new();
    map.insert("journal".to_string(), journal);
    map.insert("result".to_string(), result);
    if let Some(error) = error {
        map.insert("error".to_string(), Value::String(error.code.to_string()));
        if let Some(id) = &error.error_id {
            map.insert("errorId".to_string(), Value::String(id.clone()));
        }
    }
    serde_json::to_string(&Value::Object(map)).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Dates (Howard Hinnant civil-date algorithms, second precision)
// ---------------------------------------------------------------------------

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

fn parse_digits(bytes: &[u8], start: usize, count: usize) -> Option<i64> {
    let mut value = 0_i64;
    for offset in 0..count {
        let byte = *bytes.get(start + offset)?;
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value * 10 + i64::from(byte - b'0');
    }
    Some(value)
}

fn parse_iso8601(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() != 20 && bytes.len() != 25 {
        return None;
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year = parse_digits(bytes, 0, 4)?;
    let month = parse_digits(bytes, 5, 2)?;
    let day = parse_digits(bytes, 8, 2)?;
    let hour = parse_digits(bytes, 11, 2)?;
    let minute = parse_digits(bytes, 14, 2)?;
    let second = parse_digits(bytes, 17, 2)?;
    if !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let offset_seconds = if bytes.len() == 20 {
        if bytes[19] != b'Z' {
            return None;
        }
        0
    } else {
        let sign = match bytes[19] {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        if bytes[22] != b':' {
            return None;
        }
        let offset_hour = parse_digits(bytes, 20, 2)?;
        let offset_minute = parse_digits(bytes, 23, 2)?;
        if offset_hour > 23 || offset_minute > 59 {
            return None;
        }
        sign * (offset_hour * 3600 + offset_minute * 60)
    };
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds)
}

fn format_iso8601(epoch: i64) -> String {
    let days = epoch.div_euclid(86_400);
    let seconds = epoch.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds / 3600;
    let minute = (seconds % 3600) / 60;
    let second = seconds % 60;
    if (0..=9999).contains(&year) {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
    } else {
        format!("{year:+05}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
    }
}

// ---------------------------------------------------------------------------
// Domain model
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ServerMode {
    Official,
    SelfHosted,
    Local,
}

impl ServerMode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "official" => Some(Self::Official),
            "selfHosted" => Some(Self::SelfHosted),
            "local" => Some(Self::Local),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Official => "official",
            Self::SelfHosted => "selfHosted",
            Self::Local => "local",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AgentScope {
    server_mode: ServerMode,
    canonical_origin: String,
    account_id: Option<String>,
    host_id: String,
    agent_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SessionScope {
    agent: AgentScope,
    session_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ModelSelection {
    provider: String,
    model: String,
    reasoning_effort: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TurnConfiguration {
    model: Option<ModelSelection>,
    permission_preset: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AttachmentKind {
    Image,
    File,
}

impl AttachmentKind {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "image" => Some(Self::Image),
            "file" => Some(Self::File),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::File => "file",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptMode {
    Queue,
    Steer,
}

impl PromptMode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "queue" => Some(Self::Queue),
            "steer" => Some(Self::Steer),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Steer => "steer",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum UploadState {
    Pending,
    Uploading,
    Uploaded {
        attachment_id: String,
        byte_size: i64,
    },
    Failed {
        code: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QueuedAttachment {
    id: String,
    local_reference: String,
    kind: AttachmentKind,
    name: String,
    media_type: String,
    upload: UploadState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AttachmentRef {
    attachment_id: String,
    kind: AttachmentKind,
    name: String,
    media_type: String,
    byte_size: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PermissionChange {
    Unchanged,
    KnownUpgrade,
    KnownDowngrade,
    PendingVerification,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SettingIntent {
    scope: SessionScope,
    generation: i64,
    configuration: TurnConfiguration,
    permission_change: PermissionChange,
    setting_operation_id: String,
    bound_message_ids: Vec<String>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Draft {
    id: String,
    scope: SessionScope,
    text: String,
    workspace_path: Option<String>,
    create_operation_id: Option<String>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Conflict {
    reason: String,
    expected_revision: Option<String>,
    observed_revision: Option<String>,
    expected_configuration: Option<TurnConfiguration>,
    observed_configuration: Option<TurnConfiguration>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PauseReason {
    PermissionDowngraded {
        expected: Option<String>,
        current: Option<String>,
    },
    PermissionVerificationRequired,
    DependencyCanceled(String),
    DependencyBlocked(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfirmationReason {
    UnsubmittedLongerThan24Hours,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
enum OperationState {
    LocalIntent,
    Ready,
    Submitting,
    AwaitingQuery,
    Accepted,
    Executing,
    Completed,
    Rejected { reason: String },
    Conflict(Conflict),
    AwaitingConfirmation(ConfirmationReason),
    Paused(PauseReason),
    Canceled,
}

impl OperationState {
    fn is_unsubmitted(&self) -> bool {
        matches!(
            self,
            Self::LocalIntent | Self::Ready | Self::AwaitingConfirmation(_) | Self::Paused(_)
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum OperationKind {
    CreateSession,
    UpdateSettings {
        configuration: TurnConfiguration,
        expected_revision: Option<String>,
    },
    SendMessage {
        text: String,
        snapshot: TurnConfiguration,
        expected_revision: Option<String>,
        expected_turn_config: TurnConfiguration,
        attachments: Vec<QueuedAttachment>,
        mode: PromptMode,
    },
    StopRun {
        run_id: String,
    },
}

impl OperationKind {
    fn is_create(&self) -> bool {
        matches!(self, Self::CreateSession)
    }

    fn is_message(&self) -> bool {
        matches!(self, Self::SendMessage { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Operation {
    id: String,
    scope: SessionScope,
    kind: OperationKind,
    depends_on: Vec<String>,
    created_at: i64,
    updated_at: i64,
    submission_count: i64,
    state: OperationState,
    confirmed_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Journal {
    schema_version: i64,
    drafts: Vec<Draft>,
    intents: Vec<SettingIntent>,
    operations: Vec<Operation>,
}

impl Journal {
    fn fresh() -> Self {
        Self {
            schema_version: 1,
            drafts: Vec::new(),
            intents: Vec::new(),
            operations: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ObservedSettings {
    configuration: TurnConfiguration,
    revision: String,
    permission_generation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PermissionVerification {
    ConfirmedAtObserved(ObservedSettings),
    Conflict(Conflict),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PermissionResolutionAction {
    AcceptObserved(ObservedSettings),
    KeepLocalAtObservedRevision(String),
    Cancel,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
enum HostResult {
    Accepted,
    Executing,
    Completed,
    Rejected { reason: String },
    ResponseLost,
    Conflict(Conflict),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QueuedMessage {
    operation_id: String,
    draft_id: String,
    scope: SessionScope,
    snapshot: TurnConfiguration,
    depends_on: Vec<String>,
    attachments: Vec<QueuedAttachment>,
    mode: PromptMode,
}

// ---------------------------------------------------------------------------
// JSON -> model
// ---------------------------------------------------------------------------

type ParseResult<T> = Result<T, ()>;

fn as_object(value: &Value) -> ParseResult<&Map<String, Value>> {
    value.as_object().ok_or(())
}

fn field<'a>(object: &'a Map<String, Value>, key: &str) -> ParseResult<&'a Value> {
    object.get(key).ok_or(())
}

fn req_string(object: &Map<String, Value>, key: &str) -> ParseResult<String> {
    match field(object, key)? {
        Value::String(value) => Ok(value.clone()),
        _ => Err(()),
    }
}

fn opt_string(object: &Map<String, Value>, key: &str) -> ParseResult<Option<String>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        _ => Err(()),
    }
}

fn req_i64(object: &Map<String, Value>, key: &str) -> ParseResult<i64> {
    match field(object, key)? {
        Value::Number(number) => number.as_i64().ok_or(()),
        _ => Err(()),
    }
}

fn req_array<'a>(object: &'a Map<String, Value>, key: &str) -> ParseResult<&'a Vec<Value>> {
    match field(object, key)? {
        Value::Array(values) => Ok(values),
        _ => Err(()),
    }
}

fn parse_string_array(value: &Value) -> ParseResult<Vec<String>> {
    let values = value.as_array().ok_or(())?;
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        match value {
            Value::String(text) => result.push(text.clone()),
            _ => return Err(()),
        }
    }
    Ok(result)
}

fn req_string_array(object: &Map<String, Value>, key: &str) -> ParseResult<Vec<String>> {
    parse_string_array(field(object, key)?)
}

fn parse_date(value: &Value) -> ParseResult<i64> {
    match value {
        Value::String(text) => parse_iso8601(text).ok_or(()),
        _ => Err(()),
    }
}

fn req_date(object: &Map<String, Value>, key: &str) -> ParseResult<i64> {
    parse_date(field(object, key)?)
}

fn opt_date(object: &Map<String, Value>, key: &str) -> ParseResult<Option<i64>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => Ok(Some(parse_date(value)?)),
    }
}

fn single_variant(value: &Value) -> ParseResult<(&str, &Map<String, Value>)> {
    let object = as_object(value)?;
    if object.len() != 1 {
        return Err(());
    }
    let (name, payload) = object.iter().next().ok_or(())?;
    let payload = as_object(payload)?;
    Ok((name.as_str(), payload))
}

fn parse_agent(value: &Value) -> ParseResult<AgentScope> {
    let object = as_object(value)?;
    let server_mode = ServerMode::parse(&req_string(object, "serverMode")?).ok_or(())?;
    Ok(AgentScope {
        server_mode,
        canonical_origin: req_string(object, "canonicalOrigin")?,
        account_id: opt_string(object, "accountId")?,
        host_id: req_string(object, "hostId")?,
        agent_id: req_string(object, "agentId")?,
    })
}

fn parse_scope(value: &Value) -> ParseResult<SessionScope> {
    let object = as_object(value)?;
    Ok(SessionScope {
        agent: parse_agent(field(object, "agent")?)?,
        session_id: req_string(object, "sessionId")?,
    })
}

fn parse_model(value: &Value) -> ParseResult<ModelSelection> {
    let object = as_object(value)?;
    Ok(ModelSelection {
        provider: req_string(object, "provider")?,
        model: req_string(object, "model")?,
        reasoning_effort: opt_string(object, "reasoningEffort")?,
    })
}

fn parse_config(value: &Value) -> ParseResult<TurnConfiguration> {
    let object = as_object(value)?;
    let model = match object.get("model") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_model(value)?),
    };
    Ok(TurnConfiguration {
        model,
        permission_preset: opt_string(object, "permissionPreset")?,
    })
}

fn parse_upload(value: &Value) -> ParseResult<UploadState> {
    let (name, payload) = single_variant(value)?;
    match name {
        "pending" => Ok(UploadState::Pending),
        "uploading" => Ok(UploadState::Uploading),
        "uploaded" => Ok(UploadState::Uploaded {
            attachment_id: req_string(payload, "attachmentId")?,
            byte_size: req_i64(payload, "byteSize")?,
        }),
        "failed" => Ok(UploadState::Failed {
            code: req_string(payload, "code")?,
        }),
        _ => Err(()),
    }
}

fn parse_attachment(value: &Value) -> ParseResult<QueuedAttachment> {
    let object = as_object(value)?;
    Ok(QueuedAttachment {
        id: req_string(object, "id")?,
        local_reference: req_string(object, "localReference")?,
        kind: AttachmentKind::parse(&req_string(object, "kind")?).ok_or(())?,
        name: req_string(object, "name")?,
        media_type: req_string(object, "mediaType")?,
        upload: parse_upload(field(object, "upload")?)?,
    })
}

fn parse_attachment_ref(value: &Value) -> ParseResult<AttachmentRef> {
    let object = as_object(value)?;
    Ok(AttachmentRef {
        attachment_id: req_string(object, "attachmentId")?,
        kind: AttachmentKind::parse(&req_string(object, "kind")?).ok_or(())?,
        name: req_string(object, "name")?,
        media_type: req_string(object, "mediaType")?,
        byte_size: req_i64(object, "byteSize")?,
    })
}

fn parse_permission_change(value: &Value) -> ParseResult<PermissionChange> {
    let (name, _) = single_variant(value)?;
    match name {
        "unchanged" => Ok(PermissionChange::Unchanged),
        "knownUpgrade" => Ok(PermissionChange::KnownUpgrade),
        "knownDowngrade" => Ok(PermissionChange::KnownDowngrade),
        "pendingVerification" => Ok(PermissionChange::PendingVerification),
        _ => Err(()),
    }
}

fn parse_conflict_map(object: &Map<String, Value>) -> ParseResult<Conflict> {
    let expected_configuration = match object.get("expectedConfiguration") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_config(value)?),
    };
    let observed_configuration = match object.get("observedConfiguration") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_config(value)?),
    };
    Ok(Conflict {
        reason: req_string(object, "reason")?,
        expected_revision: opt_string(object, "expectedRevision")?,
        observed_revision: opt_string(object, "observedRevision")?,
        expected_configuration,
        observed_configuration,
    })
}

fn parse_conflict(value: &Value) -> ParseResult<Conflict> {
    parse_conflict_map(as_object(value)?)
}

fn parse_pause_reason(value: &Value) -> ParseResult<PauseReason> {
    let (name, payload) = single_variant(value)?;
    match name {
        "permissionDowngraded" => Ok(PauseReason::PermissionDowngraded {
            expected: opt_string(payload, "expected")?,
            current: opt_string(payload, "current")?,
        }),
        "permissionVerificationRequired" => Ok(PauseReason::PermissionVerificationRequired),
        "dependencyCanceled" => Ok(PauseReason::DependencyCanceled(unlabeled_string(payload)?)),
        "dependencyBlocked" => Ok(PauseReason::DependencyBlocked(unlabeled_string(payload)?)),
        _ => Err(()),
    }
}

fn unlabeled_string(payload: &Map<String, Value>) -> ParseResult<String> {
    match field(payload, "_0")? {
        Value::String(value) => Ok(value.clone()),
        _ => Err(()),
    }
}

fn parse_state(value: &Value) -> ParseResult<OperationState> {
    let (name, payload) = single_variant(value)?;
    match name {
        "localIntent" => Ok(OperationState::LocalIntent),
        "ready" => Ok(OperationState::Ready),
        "submitting" => Ok(OperationState::Submitting),
        "awaitingQuery" => Ok(OperationState::AwaitingQuery),
        "accepted" => Ok(OperationState::Accepted),
        "executing" => Ok(OperationState::Executing),
        "completed" => Ok(OperationState::Completed),
        "canceled" => Ok(OperationState::Canceled),
        "rejected" => Ok(OperationState::Rejected {
            reason: req_string(payload, "reason")?,
        }),
        "conflict" => Ok(OperationState::Conflict(parse_conflict(field(
            payload, "_0",
        )?)?)),
        "awaitingConfirmation" => {
            let (inner, _) = single_variant(field(payload, "_0")?)?;
            if inner != "unsubmittedLongerThan24Hours" {
                return Err(());
            }
            Ok(OperationState::AwaitingConfirmation(
                ConfirmationReason::UnsubmittedLongerThan24Hours,
            ))
        }
        "paused" => Ok(OperationState::Paused(parse_pause_reason(field(
            payload, "_0",
        )?)?)),
        _ => Err(()),
    }
}

fn parse_kind(value: &Value) -> ParseResult<OperationKind> {
    let (name, payload) = single_variant(value)?;
    match name {
        "createSession" => Ok(OperationKind::CreateSession),
        "updateSettings" => Ok(OperationKind::UpdateSettings {
            configuration: parse_config(field(payload, "configuration")?)?,
            expected_revision: opt_string(payload, "expectedRevision")?,
        }),
        "sendMessage" => {
            let attachment_values = field(payload, "attachments")?.as_array().ok_or(())?;
            let mut attachments = Vec::with_capacity(attachment_values.len());
            for value in attachment_values {
                attachments.push(parse_attachment(value)?);
            }
            Ok(OperationKind::SendMessage {
                text: req_string(payload, "text")?,
                snapshot: parse_config(field(payload, "snapshot")?)?,
                expected_revision: opt_string(payload, "expectedRevision")?,
                expected_turn_config: parse_config(field(payload, "expectedTurnConfig")?)?,
                attachments,
                mode: PromptMode::parse(&req_string(payload, "mode")?).ok_or(())?,
            })
        }
        "stopRun" => Ok(OperationKind::StopRun {
            run_id: req_string(payload, "runId")?,
        }),
        _ => Err(()),
    }
}

fn parse_draft(value: &Value) -> ParseResult<Draft> {
    let object = as_object(value)?;
    Ok(Draft {
        id: req_string(object, "id")?,
        scope: parse_scope(field(object, "scope")?)?,
        text: req_string(object, "text")?,
        workspace_path: opt_string(object, "workspacePath")?,
        create_operation_id: opt_string(object, "createOperationID")?,
        created_at: req_date(object, "createdAt")?,
        updated_at: req_date(object, "updatedAt")?,
    })
}

fn parse_intent(value: &Value) -> ParseResult<SettingIntent> {
    let object = as_object(value)?;
    Ok(SettingIntent {
        scope: parse_scope(field(object, "scope")?)?,
        generation: req_i64(object, "generation")?,
        configuration: parse_config(field(object, "configuration")?)?,
        permission_change: parse_permission_change(field(object, "permissionChange")?)?,
        setting_operation_id: req_string(object, "settingOperationID")?,
        bound_message_ids: req_string_array(object, "boundMessageIDs")?,
        created_at: req_date(object, "createdAt")?,
        updated_at: req_date(object, "updatedAt")?,
    })
}

fn parse_operation(value: &Value) -> ParseResult<Operation> {
    let object = as_object(value)?;
    Ok(Operation {
        id: req_string(object, "id")?,
        scope: parse_scope(field(object, "scope")?)?,
        kind: parse_kind(field(object, "kind")?)?,
        depends_on: req_string_array(object, "dependsOn")?,
        created_at: req_date(object, "createdAt")?,
        updated_at: req_date(object, "updatedAt")?,
        submission_count: req_i64(object, "submissionCount")?,
        state: parse_state(field(object, "state")?)?,
        confirmed_at: opt_date(object, "confirmedAt")?,
    })
}

fn parse_journal_value(value: &Value) -> ParseResult<Journal> {
    let object = as_object(value)?;
    let schema_version = req_i64(object, "schemaVersion")?;
    let mut drafts = Vec::new();
    for value in req_array(object, "drafts")? {
        drafts.push(parse_draft(value)?);
    }
    let mut intents = Vec::new();
    for value in req_array(object, "intents")? {
        intents.push(parse_intent(value)?);
    }
    let mut operations = Vec::new();
    for value in req_array(object, "operations")? {
        operations.push(parse_operation(value)?);
    }
    let journal = Journal {
        schema_version,
        drafts,
        intents,
        operations,
    };
    if schema_version != 1 || !validate_journal(&journal) {
        return Err(());
    }
    Ok(journal)
}

fn parse_journal(text: &str) -> ParseResult<Journal> {
    let value: Value = serde_json::from_str(text).map_err(|_| ())?;
    parse_journal_value(&value)
}

fn parse_observed_map(object: &Map<String, Value>) -> ParseResult<ObservedSettings> {
    Ok(ObservedSettings {
        configuration: parse_config(field(object, "configuration")?)?,
        revision: req_string(object, "revision")?,
        permission_generation: opt_string(object, "permissionGeneration")?,
    })
}

fn parse_observed(value: &Value) -> ParseResult<ObservedSettings> {
    parse_observed_map(as_object(value)?)
}

fn parse_host_result(value: &Value) -> ParseResult<HostResult> {
    let (name, payload) = single_variant(value)?;
    match name {
        "accepted" => Ok(HostResult::Accepted),
        "executing" => Ok(HostResult::Executing),
        "completed" => Ok(HostResult::Completed),
        "rejected" => Ok(HostResult::Rejected {
            reason: req_string(payload, "reason")?,
        }),
        "responseLost" => Ok(HostResult::ResponseLost),
        "conflict" => Ok(HostResult::Conflict(parse_conflict(field(payload, "_0")?)?)),
        _ => Err(()),
    }
}

fn parse_permission_verification(value: &Value) -> ParseResult<PermissionVerification> {
    let (name, payload) = single_variant(value)?;
    match name {
        "confirmedAtObserved" => {
            let observed = match payload.get("_0") {
                Some(value) => parse_observed(value)?,
                None => parse_observed_map(payload)?,
            };
            Ok(PermissionVerification::ConfirmedAtObserved(observed))
        }
        "conflict" => {
            let conflict = match payload.get("_0") {
                Some(value) => parse_conflict(value)?,
                None => parse_conflict_map(payload)?,
            };
            Ok(PermissionVerification::Conflict(conflict))
        }
        _ => Err(()),
    }
}

fn parse_permission_action(value: &Value) -> ParseResult<PermissionResolutionAction> {
    let object = as_object(value)?;
    if object.len() != 1 {
        return Err(());
    }
    let (name, payload) = object.iter().next().ok_or(())?;
    match name.as_str() {
        "acceptObserved" => {
            let map = as_object(payload)?;
            let observed = match map.get("_0") {
                Some(value) => parse_observed(value)?,
                None => parse_observed_map(map)?,
            };
            Ok(PermissionResolutionAction::AcceptObserved(observed))
        }
        "keepLocalAtObservedRevision" => match payload {
            Value::String(revision) => Ok(PermissionResolutionAction::KeepLocalAtObservedRevision(
                revision.clone(),
            )),
            Value::Object(map) => Ok(PermissionResolutionAction::KeepLocalAtObservedRevision(
                unlabeled_string(map)?,
            )),
            _ => Err(()),
        },
        "cancel" => {
            if payload.is_object() {
                Ok(PermissionResolutionAction::Cancel)
            } else {
                Err(())
            }
        }
        _ => Err(()),
    }
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

const COMMAND_NAMES: &[&str] = &[
    "latestIntent",
    "draft",
    "drafts",
    "operations",
    "beginDraft",
    "bindDraft",
    "recordSelection",
    "queueMessage",
    "prepareSubmission",
    "confirmUnsubmitted",
    "recordHostResult",
    "recordSettingsCompletion",
    "markAttachmentUploading",
    "recordAttachmentUploaded",
    "recordAttachmentUploadFailure",
    "resolvePermissionVerification",
    "resolvePermissionAction",
    "recoverUnsubmitted",
    "cancel",
    "requestStop",
];

#[derive(Clone, Debug)]
enum Command {
    LatestIntent {
        scope: SessionScope,
    },
    Draft {
        scope: SessionScope,
    },
    Drafts,
    Operations {
        scope: SessionScope,
    },
    BeginDraft {
        agent: AgentScope,
        text: String,
        configuration: TurnConfiguration,
        expected_revision: Option<String>,
        workspace_path: Option<String>,
        draft_id: String,
        create_operation_id: String,
        settings_operation_id: String,
    },
    BindDraft {
        draft_id: String,
        target_scope: SessionScope,
    },
    RecordSelection {
        scope: SessionScope,
        configuration: TurnConfiguration,
        permission_change: PermissionChange,
        expected_revision: Option<String>,
        operation_id: String,
    },
    QueueMessage {
        scope: SessionScope,
        text: String,
        expected_revision: String,
        expected_turn_config: TurnConfiguration,
        attachments: Vec<QueuedAttachment>,
        mode: PromptMode,
        operation_id: String,
        draft_id: String,
    },
    PrepareSubmission {
        scope: SessionScope,
        operation_id: String,
    },
    ConfirmUnsubmitted {
        scope: SessionScope,
        operation_id: String,
    },
    RecordHostResult {
        scope: SessionScope,
        operation_id: String,
        result: HostResult,
    },
    RecordSettingsCompletion {
        scope: SessionScope,
        operation_id: String,
        configuration: TurnConfiguration,
        revision: String,
    },
    MarkAttachmentUploading {
        scope: SessionScope,
        message_id: String,
        attachment_id: String,
    },
    RecordAttachmentUploaded {
        scope: SessionScope,
        message_id: String,
        attachment_id: String,
        reference: AttachmentRef,
    },
    RecordAttachmentUploadFailure {
        scope: SessionScope,
        message_id: String,
        attachment_id: String,
        code: String,
    },
    ResolvePermissionVerification {
        scope: SessionScope,
        generation: i64,
        verification: PermissionVerification,
    },
    ResolvePermissionAction {
        scope: SessionScope,
        operation_id: String,
        action: PermissionResolutionAction,
    },
    RecoverUnsubmitted,
    Cancel {
        scope: SessionScope,
        operation_id: String,
    },
    RequestStop {
        scope: SessionScope,
        run_id: String,
        operation_id: String,
    },
}

fn create_id(object: &Map<String, Value>, key: &str) -> ParseResult<String> {
    let value = req_string(object, key)?;
    if value.is_empty() {
        return Err(());
    }
    Ok(value)
}

fn parse_mode(object: &Map<String, Value>) -> ParseResult<PromptMode> {
    match object.get("mode") {
        None | Some(Value::Null) => Ok(PromptMode::Queue),
        Some(Value::String(value)) => PromptMode::parse(value).ok_or(()),
        _ => Err(()),
    }
}

fn parse_attachments_field(object: &Map<String, Value>) -> ParseResult<Vec<QueuedAttachment>> {
    match object.get("attachments") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => {
            let values = value.as_array().ok_or(())?;
            let mut attachments = Vec::with_capacity(values.len());
            for value in values {
                attachments.push(parse_attachment(value)?);
            }
            Ok(attachments)
        }
    }
}

fn parse_command(command_json: &str) -> ParseResult<Command> {
    let value: Value = serde_json::from_str(command_json).map_err(|_| ())?;
    let root = as_object(&value)?;
    let (name, fields): (&str, &Map<String, Value>) = if let Some(kind) = root.get("type") {
        match kind {
            Value::String(name) => (name.as_str(), root),
            _ => return Err(()),
        }
    } else if let Some(kind) = root.get("command") {
        match kind {
            Value::String(name) => (name.as_str(), root),
            _ => return Err(()),
        }
    } else if root.len() == 1 {
        let (key, payload) = root.iter().next().ok_or(())?;
        if !COMMAND_NAMES.contains(&key.as_str()) {
            return Err(());
        }
        (key.as_str(), as_object(payload)?)
    } else {
        return Err(());
    };

    match name {
        "latestIntent" => Ok(Command::LatestIntent {
            scope: parse_scope(field(fields, "scope")?)?,
        }),
        "draft" => Ok(Command::Draft {
            scope: parse_scope(field(fields, "scope")?)?,
        }),
        "drafts" => Ok(Command::Drafts),
        "operations" => Ok(Command::Operations {
            scope: parse_scope(field(fields, "scope")?)?,
        }),
        "beginDraft" => Ok(Command::BeginDraft {
            agent: parse_agent(field(fields, "agent")?)?,
            text: req_string(fields, "text")?,
            configuration: parse_config(field(fields, "configuration")?)?,
            expected_revision: opt_string(fields, "expectedRevision")?,
            workspace_path: opt_string(fields, "workspacePath")?,
            draft_id: create_id(fields, "draftId")?,
            create_operation_id: create_id(fields, "createOperationId")?,
            settings_operation_id: create_id(fields, "settingsOperationId")?,
        }),
        "bindDraft" => Ok(Command::BindDraft {
            draft_id: req_string(fields, "draftId")?,
            target_scope: parse_scope(field(fields, "targetScope")?)?,
        }),
        "recordSelection" => {
            let permission_change = match fields.get("permissionChange") {
                None | Some(Value::Null) => PermissionChange::Unchanged,
                Some(value) => parse_permission_change(value)?,
            };
            Ok(Command::RecordSelection {
                scope: parse_scope(field(fields, "scope")?)?,
                configuration: parse_config(field(fields, "configuration")?)?,
                permission_change,
                expected_revision: opt_string(fields, "expectedRevision")?,
                operation_id: create_id(fields, "operationId")?,
            })
        }
        "queueMessage" => Ok(Command::QueueMessage {
            scope: parse_scope(field(fields, "scope")?)?,
            text: req_string(fields, "text")?,
            expected_revision: req_string(fields, "expectedRevision")?,
            expected_turn_config: parse_config(field(fields, "expectedTurnConfig")?)?,
            attachments: parse_attachments_field(fields)?,
            mode: parse_mode(fields)?,
            operation_id: create_id(fields, "operationId")?,
            draft_id: create_id(fields, "draftId")?,
        }),
        "prepareSubmission" => Ok(Command::PrepareSubmission {
            scope: parse_scope(field(fields, "scope")?)?,
            operation_id: req_string(fields, "operationId")?,
        }),
        "confirmUnsubmitted" => Ok(Command::ConfirmUnsubmitted {
            scope: parse_scope(field(fields, "scope")?)?,
            operation_id: req_string(fields, "operationId")?,
        }),
        "recordHostResult" => Ok(Command::RecordHostResult {
            scope: parse_scope(field(fields, "scope")?)?,
            operation_id: req_string(fields, "operationId")?,
            result: parse_host_result(field(fields, "result")?)?,
        }),
        "recordSettingsCompletion" => Ok(Command::RecordSettingsCompletion {
            scope: parse_scope(field(fields, "scope")?)?,
            operation_id: req_string(fields, "operationId")?,
            configuration: parse_config(field(fields, "configuration")?)?,
            revision: req_string(fields, "revision")?,
        }),
        "markAttachmentUploading" => Ok(Command::MarkAttachmentUploading {
            scope: parse_scope(field(fields, "scope")?)?,
            message_id: req_string(fields, "messageId")?,
            attachment_id: req_string(fields, "attachmentId")?,
        }),
        "recordAttachmentUploaded" => Ok(Command::RecordAttachmentUploaded {
            scope: parse_scope(field(fields, "scope")?)?,
            message_id: req_string(fields, "messageId")?,
            attachment_id: req_string(fields, "attachmentId")?,
            reference: parse_attachment_ref(field(fields, "ref")?)?,
        }),
        "recordAttachmentUploadFailure" => Ok(Command::RecordAttachmentUploadFailure {
            scope: parse_scope(field(fields, "scope")?)?,
            message_id: req_string(fields, "messageId")?,
            attachment_id: req_string(fields, "attachmentId")?,
            code: req_string(fields, "code")?,
        }),
        "resolvePermissionVerification" => Ok(Command::ResolvePermissionVerification {
            scope: parse_scope(field(fields, "scope")?)?,
            generation: req_i64(fields, "generation")?,
            verification: parse_permission_verification(field(fields, "verification")?)?,
        }),
        "resolvePermissionAction" => Ok(Command::ResolvePermissionAction {
            scope: parse_scope(field(fields, "scope")?)?,
            operation_id: req_string(fields, "operationId")?,
            action: parse_permission_action(field(fields, "action")?)?,
        }),
        "recoverUnsubmitted" => Ok(Command::RecoverUnsubmitted),
        "cancel" => Ok(Command::Cancel {
            scope: parse_scope(field(fields, "scope")?)?,
            operation_id: req_string(fields, "operationId")?,
        }),
        "requestStop" => Ok(Command::RequestStop {
            scope: parse_scope(field(fields, "scope")?)?,
            run_id: req_string(fields, "runId")?,
            operation_id: create_id(fields, "operationId")?,
        }),
        _ => Err(()),
    }
}

// ---------------------------------------------------------------------------
// Model -> JSON
// ---------------------------------------------------------------------------

fn empty_payload() -> Value {
    Value::Object(Map::new())
}

fn variant(name: &str, payload: Value) -> Value {
    let mut map = Map::new();
    map.insert(name.to_string(), payload);
    Value::Object(map)
}

fn agent_to_json(agent: &AgentScope) -> Value {
    let mut map = Map::new();
    map.insert(
        "serverMode".to_string(),
        Value::String(agent.server_mode.as_str().to_string()),
    );
    map.insert(
        "canonicalOrigin".to_string(),
        Value::String(agent.canonical_origin.clone()),
    );
    if let Some(account_id) = &agent.account_id {
        map.insert("accountId".to_string(), Value::String(account_id.clone()));
    }
    map.insert("hostId".to_string(), Value::String(agent.host_id.clone()));
    map.insert("agentId".to_string(), Value::String(agent.agent_id.clone()));
    Value::Object(map)
}

fn scope_to_json(scope: &SessionScope) -> Value {
    let mut map = Map::new();
    map.insert("agent".to_string(), agent_to_json(&scope.agent));
    map.insert(
        "sessionId".to_string(),
        Value::String(scope.session_id.clone()),
    );
    Value::Object(map)
}

fn model_to_json(model: &ModelSelection) -> Value {
    let mut map = Map::new();
    map.insert(
        "provider".to_string(),
        Value::String(model.provider.clone()),
    );
    map.insert("model".to_string(), Value::String(model.model.clone()));
    if let Some(effort) = &model.reasoning_effort {
        map.insert("reasoningEffort".to_string(), Value::String(effort.clone()));
    }
    Value::Object(map)
}

fn config_to_json(config: &TurnConfiguration) -> Value {
    let mut map = Map::new();
    if let Some(model) = &config.model {
        map.insert("model".to_string(), model_to_json(model));
    }
    if let Some(preset) = &config.permission_preset {
        map.insert(
            "permissionPreset".to_string(),
            Value::String(preset.clone()),
        );
    }
    Value::Object(map)
}

fn upload_to_json(upload: &UploadState) -> Value {
    match upload {
        UploadState::Pending => variant("pending", empty_payload()),
        UploadState::Uploading => variant("uploading", empty_payload()),
        UploadState::Uploaded {
            attachment_id,
            byte_size,
        } => {
            let mut map = Map::new();
            map.insert(
                "attachmentId".to_string(),
                Value::String(attachment_id.clone()),
            );
            map.insert("byteSize".to_string(), json!(byte_size));
            variant("uploaded", Value::Object(map))
        }
        UploadState::Failed { code } => {
            let mut map = Map::new();
            map.insert("code".to_string(), Value::String(code.clone()));
            variant("failed", Value::Object(map))
        }
    }
}

fn attachment_to_json(attachment: &QueuedAttachment) -> Value {
    let mut map = Map::new();
    map.insert("id".to_string(), Value::String(attachment.id.clone()));
    map.insert(
        "localReference".to_string(),
        Value::String(attachment.local_reference.clone()),
    );
    map.insert(
        "kind".to_string(),
        Value::String(attachment.kind.as_str().to_string()),
    );
    map.insert("name".to_string(), Value::String(attachment.name.clone()));
    map.insert(
        "mediaType".to_string(),
        Value::String(attachment.media_type.clone()),
    );
    map.insert("upload".to_string(), upload_to_json(&attachment.upload));
    Value::Object(map)
}

fn permission_change_to_json(change: PermissionChange) -> Value {
    match change {
        PermissionChange::Unchanged => variant("unchanged", empty_payload()),
        PermissionChange::KnownUpgrade => variant("knownUpgrade", empty_payload()),
        PermissionChange::KnownDowngrade => variant("knownDowngrade", empty_payload()),
        PermissionChange::PendingVerification => variant("pendingVerification", empty_payload()),
    }
}

fn intent_to_json(intent: &SettingIntent) -> Value {
    let mut map = Map::new();
    map.insert("scope".to_string(), scope_to_json(&intent.scope));
    map.insert("generation".to_string(), json!(intent.generation));
    map.insert(
        "configuration".to_string(),
        config_to_json(&intent.configuration),
    );
    map.insert(
        "permissionChange".to_string(),
        permission_change_to_json(intent.permission_change),
    );
    map.insert(
        "settingOperationID".to_string(),
        Value::String(intent.setting_operation_id.clone()),
    );
    map.insert(
        "boundMessageIDs".to_string(),
        Value::Array(
            intent
                .bound_message_ids
                .iter()
                .map(|id| Value::String(id.clone()))
                .collect(),
        ),
    );
    map.insert(
        "createdAt".to_string(),
        Value::String(format_iso8601(intent.created_at)),
    );
    map.insert(
        "updatedAt".to_string(),
        Value::String(format_iso8601(intent.updated_at)),
    );
    Value::Object(map)
}

fn draft_to_json(draft: &Draft) -> Value {
    let mut map = Map::new();
    map.insert("id".to_string(), Value::String(draft.id.clone()));
    map.insert("scope".to_string(), scope_to_json(&draft.scope));
    map.insert("text".to_string(), Value::String(draft.text.clone()));
    if let Some(workspace_path) = &draft.workspace_path {
        map.insert(
            "workspacePath".to_string(),
            Value::String(workspace_path.clone()),
        );
    }
    if let Some(create_operation_id) = &draft.create_operation_id {
        map.insert(
            "createOperationID".to_string(),
            Value::String(create_operation_id.clone()),
        );
    }
    map.insert(
        "createdAt".to_string(),
        Value::String(format_iso8601(draft.created_at)),
    );
    map.insert(
        "updatedAt".to_string(),
        Value::String(format_iso8601(draft.updated_at)),
    );
    Value::Object(map)
}

fn conflict_to_json(conflict: &Conflict) -> Value {
    let mut map = Map::new();
    map.insert("reason".to_string(), Value::String(conflict.reason.clone()));
    if let Some(expected_revision) = &conflict.expected_revision {
        map.insert(
            "expectedRevision".to_string(),
            Value::String(expected_revision.clone()),
        );
    }
    if let Some(observed_revision) = &conflict.observed_revision {
        map.insert(
            "observedRevision".to_string(),
            Value::String(observed_revision.clone()),
        );
    }
    if let Some(expected_configuration) = &conflict.expected_configuration {
        map.insert(
            "expectedConfiguration".to_string(),
            config_to_json(expected_configuration),
        );
    }
    if let Some(observed_configuration) = &conflict.observed_configuration {
        map.insert(
            "observedConfiguration".to_string(),
            config_to_json(observed_configuration),
        );
    }
    Value::Object(map)
}

fn pause_reason_to_json(reason: &PauseReason) -> Value {
    match reason {
        PauseReason::PermissionDowngraded { expected, current } => {
            let mut map = Map::new();
            if let Some(expected) = expected {
                map.insert("expected".to_string(), Value::String(expected.clone()));
            }
            if let Some(current) = current {
                map.insert("current".to_string(), Value::String(current.clone()));
            }
            variant("permissionDowngraded", Value::Object(map))
        }
        PauseReason::PermissionVerificationRequired => {
            variant("permissionVerificationRequired", empty_payload())
        }
        PauseReason::DependencyCanceled(id) => variant("dependencyCanceled", json!({ "_0": id })),
        PauseReason::DependencyBlocked(id) => variant("dependencyBlocked", json!({ "_0": id })),
    }
}

fn state_to_json(state: &OperationState) -> Value {
    match state {
        OperationState::LocalIntent => variant("localIntent", empty_payload()),
        OperationState::Ready => variant("ready", empty_payload()),
        OperationState::Submitting => variant("submitting", empty_payload()),
        OperationState::AwaitingQuery => variant("awaitingQuery", empty_payload()),
        OperationState::Accepted => variant("accepted", empty_payload()),
        OperationState::Executing => variant("executing", empty_payload()),
        OperationState::Completed => variant("completed", empty_payload()),
        OperationState::Canceled => variant("canceled", empty_payload()),
        OperationState::Rejected { reason } => variant("rejected", json!({ "reason": reason })),
        OperationState::Conflict(conflict) => {
            variant("conflict", json!({ "_0": conflict_to_json(conflict) }))
        }
        OperationState::AwaitingConfirmation(ConfirmationReason::UnsubmittedLongerThan24Hours) => {
            variant(
                "awaitingConfirmation",
                json!({ "_0": { "unsubmittedLongerThan24Hours": {} } }),
            )
        }
        OperationState::Paused(reason) => {
            variant("paused", json!({ "_0": pause_reason_to_json(reason) }))
        }
    }
}

fn kind_to_json(kind: &OperationKind) -> Value {
    match kind {
        OperationKind::CreateSession => variant("createSession", empty_payload()),
        OperationKind::UpdateSettings {
            configuration,
            expected_revision,
        } => {
            let mut map = Map::new();
            map.insert("configuration".to_string(), config_to_json(configuration));
            if let Some(revision) = expected_revision {
                map.insert(
                    "expectedRevision".to_string(),
                    Value::String(revision.clone()),
                );
            }
            variant("updateSettings", Value::Object(map))
        }
        OperationKind::SendMessage {
            text,
            snapshot,
            expected_revision,
            expected_turn_config,
            attachments,
            mode,
        } => {
            let mut map = Map::new();
            map.insert("text".to_string(), Value::String(text.clone()));
            map.insert("snapshot".to_string(), config_to_json(snapshot));
            if let Some(revision) = expected_revision {
                map.insert(
                    "expectedRevision".to_string(),
                    Value::String(revision.clone()),
                );
            }
            map.insert(
                "expectedTurnConfig".to_string(),
                config_to_json(expected_turn_config),
            );
            map.insert(
                "attachments".to_string(),
                Value::Array(attachments.iter().map(attachment_to_json).collect()),
            );
            map.insert("mode".to_string(), Value::String(mode.as_str().to_string()));
            variant("sendMessage", Value::Object(map))
        }
        OperationKind::StopRun { run_id } => variant("stopRun", json!({ "runId": run_id })),
    }
}

fn operation_to_json(operation: &Operation) -> Value {
    let mut map = Map::new();
    map.insert("id".to_string(), Value::String(operation.id.clone()));
    map.insert("scope".to_string(), scope_to_json(&operation.scope));
    map.insert("kind".to_string(), kind_to_json(&operation.kind));
    map.insert(
        "dependsOn".to_string(),
        Value::Array(
            operation
                .depends_on
                .iter()
                .map(|id| Value::String(id.clone()))
                .collect(),
        ),
    );
    map.insert(
        "createdAt".to_string(),
        Value::String(format_iso8601(operation.created_at)),
    );
    map.insert(
        "updatedAt".to_string(),
        Value::String(format_iso8601(operation.updated_at)),
    );
    map.insert(
        "submissionCount".to_string(),
        json!(operation.submission_count),
    );
    map.insert("state".to_string(), state_to_json(&operation.state));
    if let Some(confirmed_at) = operation.confirmed_at {
        map.insert(
            "confirmedAt".to_string(),
            Value::String(format_iso8601(confirmed_at)),
        );
    }
    Value::Object(map)
}

fn queued_message_to_json(message: &QueuedMessage) -> Value {
    let mut map = Map::new();
    map.insert(
        "operationID".to_string(),
        Value::String(message.operation_id.clone()),
    );
    map.insert(
        "draftID".to_string(),
        Value::String(message.draft_id.clone()),
    );
    map.insert("scope".to_string(), scope_to_json(&message.scope));
    map.insert("snapshot".to_string(), config_to_json(&message.snapshot));
    map.insert(
        "dependsOn".to_string(),
        Value::Array(
            message
                .depends_on
                .iter()
                .map(|id| Value::String(id.clone()))
                .collect(),
        ),
    );
    map.insert(
        "attachments".to_string(),
        Value::Array(message.attachments.iter().map(attachment_to_json).collect()),
    );
    map.insert(
        "mode".to_string(),
        Value::String(message.mode.as_str().to_string()),
    );
    Value::Object(map)
}

fn journal_to_json(journal: &Journal) -> Value {
    let mut map = Map::new();
    map.insert("schemaVersion".to_string(), json!(journal.schema_version));
    map.insert(
        "drafts".to_string(),
        Value::Array(journal.drafts.iter().map(draft_to_json).collect()),
    );
    map.insert(
        "intents".to_string(),
        Value::Array(journal.intents.iter().map(intent_to_json).collect()),
    );
    map.insert(
        "operations".to_string(),
        Value::Array(journal.operations.iter().map(operation_to_json).collect()),
    );
    Value::Object(map)
}

impl Journal {
    fn to_json(&self) -> Value {
        journal_to_json(self)
    }
}

// ---------------------------------------------------------------------------
// Validation and shared helpers
// ---------------------------------------------------------------------------

fn validate_journal(journal: &Journal) -> bool {
    let mut draft_ids: HashSet<&str> = HashSet::new();
    for draft in &journal.drafts {
        if draft.id.is_empty() || !draft_ids.insert(draft.id.as_str()) {
            return false;
        }
        if !is_complete_scope(&draft.scope) {
            return false;
        }
    }

    let mut operation_ids: HashSet<&str> = HashSet::new();
    for operation in &journal.operations {
        if operation.id.is_empty() || !operation_ids.insert(operation.id.as_str()) {
            return false;
        }
    }
    for operation in &journal.operations {
        if !is_complete_scope(&operation.scope) {
            return false;
        }
        for dependency in &operation.depends_on {
            if !operation_ids.contains(dependency.as_str()) {
                return false;
            }
        }
    }

    let mut generations: HashSet<(SessionScope, i64)> = HashSet::new();
    for intent in &journal.intents {
        if !is_complete_scope(&intent.scope) || intent.generation <= 0 {
            return false;
        }
        if !operation_ids.contains(intent.setting_operation_id.as_str()) {
            return false;
        }
        for id in &intent.bound_message_ids {
            if !operation_ids.contains(id.as_str()) {
                return false;
            }
        }
        if !generations.insert((intent.scope.clone(), intent.generation)) {
            return false;
        }
    }
    true
}

fn is_complete_scope(scope: &SessionScope) -> bool {
    !scope.session_id.trim().is_empty()
}

fn require_valid_scope(scope: &SessionScope) -> Result<(), OutboxError> {
    if is_complete_scope(scope) {
        Ok(())
    } else {
        Err(OutboxError::new("invalidScope"))
    }
}

fn operation_index(
    journal: &Journal,
    id: &str,
    scope: &SessionScope,
) -> Result<usize, OutboxError> {
    let index = journal
        .operations
        .iter()
        .position(|operation| operation.id == id)
        .ok_or_else(|| OutboxError::new("operationNotFound"))?;
    if journal.operations[index].scope != *scope {
        return Err(OutboxError::new("scopeMismatch"));
    }
    Ok(index)
}

fn latest_intent<'a>(
    intents: &'a [SettingIntent],
    scope: &SessionScope,
) -> Option<&'a SettingIntent> {
    let mut best: Option<&SettingIntent> = None;
    for intent in intents {
        if intent.scope != *scope {
            continue;
        }
        match best {
            None => best = Some(intent),
            Some(current) => {
                if intent.generation > current.generation {
                    best = Some(intent);
                }
            }
        }
    }
    best
}

fn latest_draft<'a>(drafts: &'a [Draft], scope: &SessionScope) -> Option<&'a Draft> {
    let mut best: Option<&Draft> = None;
    for draft in drafts {
        if draft.scope != *scope {
            continue;
        }
        match best {
            None => best = Some(draft),
            Some(current) => {
                if draft.updated_at > current.updated_at {
                    best = Some(draft);
                }
            }
        }
    }
    best
}

fn upsert_operation(operations: &mut Vec<Operation>, operation: Operation) {
    if let Some(index) = operations
        .iter()
        .position(|existing| existing.id == operation.id)
    {
        operations[index] = operation;
    } else {
        operations.push(operation);
    }
}

fn upsert_draft(drafts: &mut Vec<Draft>, draft: Draft) {
    if let Some(index) = drafts.iter().position(|existing| existing.id == draft.id) {
        drafts[index] = draft;
    } else {
        drafts.push(draft);
    }
}

fn draft_dependencies(
    operations: &[Operation],
    scope: &SessionScope,
    excluded: &str,
) -> Vec<String> {
    let mut result = Vec::new();
    for operation in operations {
        if operation.scope != *scope || operation.id == excluded {
            continue;
        }
        if !operation.kind.is_create() {
            continue;
        }
        if !matches!(operation.state, OperationState::Completed) {
            continue;
        }
        result.push(operation.id.clone());
    }
    result
}

fn unique_ids(ids: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn configuration_satisfies(observed: &TurnConfiguration, intended: &TurnConfiguration) -> bool {
    (intended.model.is_none() || intended.model == observed.model)
        && (intended.permission_preset.is_none()
            || intended.permission_preset == observed.permission_preset)
}

fn pause_older_messages_for_downgrade(
    operations: &mut [Operation],
    scope: &SessionScope,
    configuration: &TurnConfiguration,
    now: i64,
) {
    for operation in operations.iter_mut() {
        if operation.scope != *scope || !operation.state.is_unsubmitted() {
            continue;
        }
        let snapshot_preset = match &operation.kind {
            OperationKind::SendMessage { snapshot, .. } => &snapshot.permission_preset,
            _ => continue,
        };
        if *snapshot_preset == configuration.permission_preset {
            continue;
        }
        let expected = snapshot_preset.clone();
        operation.state = OperationState::Paused(PauseReason::PermissionDowngraded {
            expected,
            current: configuration.permission_preset.clone(),
        });
        operation.updated_at = now;
        operation.confirmed_at = None;
    }
}

fn cascade_conflict(
    conflict: &Conflict,
    intent: &SettingIntent,
    operations: &mut [Operation],
    now: i64,
) {
    for operation in operations.iter_mut() {
        if !intent.bound_message_ids.contains(&operation.id) {
            continue;
        }
        if !operation.state.is_unsubmitted() {
            continue;
        }
        operation.state = OperationState::Conflict(conflict.clone());
        operation.updated_at = now;
        operation.confirmed_at = None;
    }
}

fn can_accept(state: &OperationState) -> bool {
    matches!(
        state,
        OperationState::Submitting | OperationState::AwaitingQuery | OperationState::Accepted
    )
}

fn can_execute(state: &OperationState) -> bool {
    matches!(
        state,
        OperationState::Submitting
            | OperationState::AwaitingQuery
            | OperationState::Accepted
            | OperationState::Executing
    )
}

fn can_complete(state: &OperationState) -> bool {
    matches!(
        state,
        OperationState::Accepted | OperationState::Executing | OperationState::Completed
    )
}

fn can_receive_host_failure(state: &OperationState) -> bool {
    matches!(
        state,
        OperationState::Submitting
            | OperationState::AwaitingQuery
            | OperationState::Accepted
            | OperationState::Executing
    )
}

fn can_lose_response(state: &OperationState) -> bool {
    matches!(
        state,
        OperationState::Submitting
            | OperationState::Accepted
            | OperationState::Executing
            | OperationState::AwaitingQuery
    )
}

fn transition_error(state: &OperationState) -> OutboxError {
    match state {
        OperationState::Completed | OperationState::Canceled => {
            OutboxError::new("terminalOperation")
        }
        OperationState::Rejected { .. }
        | OperationState::Conflict(_)
        | OperationState::Paused(_)
        | OperationState::AwaitingConfirmation(_)
        | OperationState::LocalIntent
        | OperationState::Ready => OutboxError::new("operationNotReady"),
        OperationState::Submitting
        | OperationState::AwaitingQuery
        | OperationState::Accepted
        | OperationState::Executing => OutboxError::new("responsePending"),
    }
}

// ---------------------------------------------------------------------------
// Command execution
// ---------------------------------------------------------------------------

fn run_command(
    journal: &Journal,
    command: Command,
    now: i64,
) -> Result<(Journal, Value), RunError> {
    match command {
        Command::LatestIntent { scope } => {
            let result = latest_intent(&journal.intents, &scope)
                .map(intent_to_json)
                .unwrap_or(Value::Null);
            Ok((journal.clone(), result))
        }
        Command::Draft { scope } => {
            let result = latest_draft(&journal.drafts, &scope)
                .map(draft_to_json)
                .unwrap_or(Value::Null);
            Ok((journal.clone(), result))
        }
        Command::Drafts => {
            let mut drafts: Vec<&Draft> = journal.drafts.iter().collect();
            drafts.sort_by_key(|draft| draft.created_at);
            let result = Value::Array(drafts.into_iter().map(draft_to_json).collect());
            Ok((journal.clone(), result))
        }
        Command::Operations { scope } => {
            let mut operations: Vec<&Operation> = journal
                .operations
                .iter()
                .filter(|operation| operation.scope == scope)
                .collect();
            operations.sort_by(|left, right| {
                if left.created_at == right.created_at {
                    left.id.cmp(&right.id)
                } else {
                    left.created_at.cmp(&right.created_at)
                }
            });
            let result = Value::Array(operations.into_iter().map(operation_to_json).collect());
            Ok((journal.clone(), result))
        }
        Command::BeginDraft {
            agent,
            text,
            configuration,
            expected_revision,
            workspace_path,
            draft_id,
            create_operation_id,
            settings_operation_id,
        } => begin_draft(
            journal,
            now,
            agent,
            text,
            configuration,
            expected_revision,
            workspace_path,
            draft_id,
            create_operation_id,
            settings_operation_id,
        ),
        Command::BindDraft {
            draft_id,
            target_scope,
        } => bind_draft(journal, now, draft_id, target_scope),
        Command::RecordSelection {
            scope,
            configuration,
            permission_change,
            expected_revision,
            operation_id,
        } => record_selection(
            journal,
            now,
            scope,
            configuration,
            permission_change,
            expected_revision,
            operation_id,
        ),
        Command::QueueMessage {
            scope,
            text,
            expected_revision,
            expected_turn_config,
            attachments,
            mode,
            operation_id,
            draft_id,
        } => queue_message(
            journal,
            now,
            scope,
            text,
            expected_revision,
            expected_turn_config,
            attachments,
            mode,
            operation_id,
            draft_id,
        ),
        Command::PrepareSubmission {
            scope,
            operation_id,
        } => prepare_submission(journal, now, scope, operation_id),
        Command::ConfirmUnsubmitted {
            scope,
            operation_id,
        } => confirm_unsubmitted(journal, now, scope, operation_id),
        Command::RecordHostResult {
            scope,
            operation_id,
            result,
        } => record_host_result(journal, now, scope, operation_id, result),
        Command::RecordSettingsCompletion {
            scope,
            operation_id,
            configuration,
            revision,
        } => record_settings_completion(journal, now, scope, operation_id, configuration, revision),
        Command::MarkAttachmentUploading {
            scope,
            message_id,
            attachment_id,
        } => update_queued_attachment(
            journal,
            now,
            &scope,
            &message_id,
            &attachment_id,
            UploadState::Uploading,
        ),
        Command::RecordAttachmentUploaded {
            scope,
            message_id,
            attachment_id,
            reference,
        } => record_attachment_uploaded(journal, now, scope, message_id, attachment_id, reference),
        Command::RecordAttachmentUploadFailure {
            scope,
            message_id,
            attachment_id,
            code,
        } => update_queued_attachment(
            journal,
            now,
            &scope,
            &message_id,
            &attachment_id,
            UploadState::Failed { code },
        ),
        Command::ResolvePermissionVerification {
            scope,
            generation,
            verification,
        } => resolve_permission_verification(journal, now, scope, generation, verification),
        Command::ResolvePermissionAction {
            scope,
            operation_id,
            action,
        } => resolve_permission_action(journal, now, scope, operation_id, action),
        Command::RecoverUnsubmitted => recover_unsubmitted(journal, now),
        Command::Cancel {
            scope,
            operation_id,
        } => cancel(journal, now, scope, operation_id),
        Command::RequestStop {
            scope,
            run_id,
            operation_id,
        } => request_stop(journal, now, scope, run_id, operation_id),
    }
}

#[allow(clippy::too_many_arguments)]
fn begin_draft(
    journal: &Journal,
    now: i64,
    agent: AgentScope,
    text: String,
    configuration: TurnConfiguration,
    expected_revision: Option<String>,
    workspace_path: Option<String>,
    draft_id: String,
    create_operation_id: String,
    settings_operation_id: String,
) -> Result<(Journal, Value), RunError> {
    let duplicate = journal.drafts.iter().any(|draft| draft.id == draft_id)
        || journal.operations.iter().any(|operation| {
            operation.id == create_operation_id || operation.id == settings_operation_id
        })
        || create_operation_id == settings_operation_id;
    if duplicate {
        return Err(RunError::plain("duplicateIdentity"));
    }

    let scope = SessionScope {
        agent,
        session_id: format!("draft-{draft_id}"),
    };
    let draft = Draft {
        id: draft_id,
        scope: scope.clone(),
        text,
        workspace_path,
        create_operation_id: Some(create_operation_id.clone()),
        created_at: now,
        updated_at: now,
    };
    let create = Operation {
        id: create_operation_id.clone(),
        scope: scope.clone(),
        kind: OperationKind::CreateSession,
        depends_on: Vec::new(),
        created_at: now,
        updated_at: now,
        submission_count: 0,
        state: OperationState::Ready,
        confirmed_at: None,
    };
    let intent = SettingIntent {
        scope: scope.clone(),
        generation: 1,
        configuration: configuration.clone(),
        permission_change: PermissionChange::Unchanged,
        setting_operation_id: settings_operation_id.clone(),
        bound_message_ids: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    let settings = Operation {
        id: settings_operation_id,
        scope,
        kind: OperationKind::UpdateSettings {
            configuration,
            expected_revision,
        },
        depends_on: vec![create_operation_id],
        created_at: now,
        updated_at: now,
        submission_count: 0,
        state: OperationState::Ready,
        confirmed_at: None,
    };

    let mut next = journal.clone();
    next.drafts.push(draft.clone());
    next.operations.push(create);
    next.intents.push(intent);
    next.operations.push(settings);
    Ok((next, draft_to_json(&draft)))
}

fn bind_draft(
    journal: &Journal,
    now: i64,
    draft_id: String,
    target_scope: SessionScope,
) -> Result<(Journal, Value), RunError> {
    if target_scope.session_id.is_empty() {
        return Err(RunError::plain("scopeMismatch"));
    }
    let draft = journal
        .drafts
        .iter()
        .find(|draft| draft.id == draft_id)
        .ok_or_else(|| RunError::plain("draftNotFound"))?
        .clone();
    if draft.scope == target_scope {
        return Ok((journal.clone(), draft_to_json(&draft)));
    }
    if draft.scope.agent != target_scope.agent {
        return Err(RunError::plain("agentMismatch"));
    }
    let occupied = journal.drafts.iter().any(|d| d.scope == target_scope)
        || journal.intents.iter().any(|i| i.scope == target_scope)
        || journal.operations.iter().any(|o| o.scope == target_scope);
    if occupied {
        return Err(RunError::plain("targetScopeOccupied"));
    }

    let old_scope = draft.scope.clone();
    let mut next = journal.clone();
    for item in next.drafts.iter_mut() {
        if item.scope == old_scope {
            item.scope = target_scope.clone();
            item.updated_at = now;
        }
    }
    for item in next.intents.iter_mut() {
        if item.scope == old_scope {
            item.scope = target_scope.clone();
            item.updated_at = now;
        }
    }
    for item in next.operations.iter_mut() {
        if item.scope == old_scope {
            item.scope = target_scope.clone();
            item.updated_at = now;
            item.confirmed_at = None;
        }
    }
    let bound = next
        .drafts
        .iter()
        .find(|item| item.id == draft_id)
        .ok_or_else(|| RunError::plain("draftNotFound"))?
        .clone();
    Ok((next, draft_to_json(&bound)))
}

fn record_selection(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    configuration: TurnConfiguration,
    permission_change: PermissionChange,
    expected_revision: Option<String>,
    supplied_operation_id: String,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;

    let previous = latest_intent(&journal.intents, &scope).cloned();
    let mut reuse: Option<Operation> = None;
    if let Some(previous) = &previous {
        if previous.bound_message_ids.is_empty() {
            if let Some(operation) = journal
                .operations
                .iter()
                .find(|operation| operation.id == previous.setting_operation_id)
            {
                if operation.state.is_unsubmitted() {
                    reuse = Some(operation.clone());
                }
            }
        }
    }

    let generation = previous
        .as_ref()
        .map_or(0, |intent| intent.generation)
        .checked_add(1)
        .ok_or_else(|| RunError::plain("badCommand"))?;
    let operation_id = reuse
        .as_ref()
        .map_or(supplied_operation_id, |operation| operation.id.clone());
    if reuse.is_none()
        && journal
            .operations
            .iter()
            .any(|operation| operation.id == operation_id)
    {
        return Err(RunError::plain("duplicateIdentity"));
    }
    let dependencies = draft_dependencies(&journal.operations, &scope, &operation_id);
    let state = match permission_change {
        PermissionChange::PendingVerification => {
            OperationState::Paused(PauseReason::PermissionVerificationRequired)
        }
        PermissionChange::Unchanged
        | PermissionChange::KnownUpgrade
        | PermissionChange::KnownDowngrade => OperationState::Ready,
    };

    let operation = Operation {
        id: operation_id.clone(),
        scope: scope.clone(),
        kind: OperationKind::UpdateSettings {
            configuration: configuration.clone(),
            expected_revision,
        },
        depends_on: dependencies,
        created_at: reuse.as_ref().map_or(now, |operation| operation.created_at),
        updated_at: now,
        submission_count: reuse
            .as_ref()
            .map_or(0, |operation| operation.submission_count),
        state,
        confirmed_at: None,
    };

    let mut next = journal.clone();
    upsert_operation(&mut next.operations, operation);
    if permission_change == PermissionChange::KnownDowngrade {
        pause_older_messages_for_downgrade(&mut next.operations, &scope, &configuration, now);
    }
    let intent = SettingIntent {
        scope,
        generation,
        configuration,
        permission_change,
        setting_operation_id: operation_id,
        bound_message_ids: Vec::new(),
        created_at: previous.as_ref().map_or(now, |intent| intent.created_at),
        updated_at: now,
    };
    next.intents.push(intent.clone());
    Ok((next, intent_to_json(&intent)))
}

#[allow(clippy::too_many_arguments)]
fn queue_message(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    text: String,
    expected_revision: String,
    expected_turn_config: TurnConfiguration,
    attachments: Vec<QueuedAttachment>,
    mode: PromptMode,
    operation_id: String,
    supplied_draft_id: String,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    if text.is_empty() && attachments.is_empty() {
        return Err(RunError::plain("emptyMessage"));
    }
    if expected_revision.trim().is_empty() {
        return Err(RunError::plain("revisionMissing"));
    }

    let intent = latest_intent(&journal.intents, &scope).cloned();
    let snapshot = intent.as_ref().map_or_else(
        || expected_turn_config.clone(),
        |intent| intent.configuration.clone(),
    );
    let setting_dependency = if let Some(intent) = &intent {
        if !journal
            .operations
            .iter()
            .any(|operation| operation.id == intent.setting_operation_id)
        {
            return Err(RunError::plain("operationNotFound"));
        }
        Some(intent.setting_operation_id.clone())
    } else {
        None
    };

    let mut dependencies = Vec::new();
    if let Some(id) = setting_dependency {
        dependencies.push(id);
    }
    dependencies.extend(draft_dependencies(
        &journal.operations,
        &scope,
        &operation_id,
    ));
    let dependencies = unique_ids(dependencies);

    for dependency_id in &dependencies {
        let dependency = journal
            .operations
            .iter()
            .find(|operation| operation.id == *dependency_id)
            .ok_or_else(|| RunError::plain("operationNotFound"))?;
        match &dependency.state {
            OperationState::Canceled
            | OperationState::Rejected { .. }
            | OperationState::Conflict(_) => {
                return Err(RunError::with_id("dependencyFailed", dependency_id.clone()));
            }
            _ => {}
        }
    }

    let existing_draft = latest_draft(&journal.drafts, &scope).cloned();
    let draft_id = existing_draft
        .as_ref()
        .map_or_else(|| supplied_draft_id.clone(), |draft| draft.id.clone());
    let create_operation_id = existing_draft
        .as_ref()
        .and_then(|draft| draft.create_operation_id.clone())
        .or_else(|| {
            journal
                .operations
                .iter()
                .find(|operation| operation.scope == scope && operation.kind.is_create())
                .map(|operation| operation.id.clone())
        });
    let draft = Draft {
        id: draft_id.clone(),
        scope: scope.clone(),
        text: text.clone(),
        workspace_path: existing_draft
            .as_ref()
            .and_then(|draft| draft.workspace_path.clone()),
        create_operation_id,
        created_at: existing_draft
            .as_ref()
            .map_or(now, |draft| draft.created_at),
        updated_at: now,
    };
    let operation = Operation {
        id: operation_id.clone(),
        scope: scope.clone(),
        kind: OperationKind::SendMessage {
            text: text.clone(),
            snapshot: snapshot.clone(),
            expected_revision: Some(expected_revision.clone()),
            expected_turn_config: expected_turn_config.clone(),
            attachments: attachments.clone(),
            mode,
        },
        depends_on: dependencies.clone(),
        created_at: now,
        updated_at: now,
        submission_count: 0,
        state: OperationState::Ready,
        confirmed_at: None,
    };

    if journal
        .operations
        .iter()
        .any(|existing| existing.id == operation_id)
    {
        return Err(RunError::plain("duplicateIdentity"));
    }
    if existing_draft.is_none()
        && journal
            .drafts
            .iter()
            .any(|existing| existing.id == draft_id)
    {
        return Err(RunError::plain("duplicateIdentity"));
    }

    let mut next = journal.clone();
    upsert_draft(&mut next.drafts, draft);
    next.operations.push(operation);
    if let Some(intent) = &intent {
        let position = next
            .intents
            .iter()
            .rposition(|item| item.scope == scope && item.generation == intent.generation)
            .ok_or_else(|| RunError::plain("intentNotFound"))?;
        let updated = &mut next.intents[position];
        updated.bound_message_ids.push(operation_id.clone());
        updated.updated_at = now;
    }
    let message = QueuedMessage {
        operation_id,
        draft_id,
        scope,
        snapshot,
        depends_on: dependencies,
        attachments,
        mode,
    };
    Ok((next, queued_message_to_json(&message)))
}

fn prepare_submission(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    operation_id: String,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let index = operation_index(journal, &operation_id, &scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let operation = journal.operations[index].clone();

    if scope.session_id.starts_with("draft-") && !operation.kind.is_create() {
        return Err(RunError::plain("operationNotReady"));
    }

    match &operation.state {
        OperationState::Submitting
        | OperationState::AwaitingQuery
        | OperationState::Accepted
        | OperationState::Executing => return Err(RunError::plain("responsePending")),
        OperationState::Completed | OperationState::Canceled => {
            return Err(RunError::plain("terminalOperation"))
        }
        OperationState::Rejected { .. }
        | OperationState::Conflict(_)
        | OperationState::Paused(_) => return Err(RunError::plain("operationNotReady")),
        OperationState::AwaitingConfirmation(_) => {
            return Err(RunError::plain("confirmationRequired"))
        }
        OperationState::LocalIntent | OperationState::Ready => {}
    }

    if operation.kind.is_message()
        && operation.confirmed_at.is_none()
        && now - operation.created_at >= STALE_UNSUBMITTED_INTERVAL
    {
        let mut next = journal.clone();
        let current = next
            .operations
            .iter()
            .position(|item| item.id == operation_id)
            .ok_or_else(|| RunError::plain("operationNotFound"))?;
        next.operations[current].updated_at = now;
        next.operations[current].state =
            OperationState::AwaitingConfirmation(ConfirmationReason::UnsubmittedLongerThan24Hours);
        next.operations[current].confirmed_at = None;
        return Err(RunError::committed(
            OutboxError::new("confirmationRequired"),
            next,
        ));
    }

    let mut resolved_kind = operation.kind.clone();
    if let OperationKind::SendMessage {
        text,
        snapshot,
        expected_revision: queued_revision,
        expected_turn_config: _,
        attachments,
        mode,
    } = &operation.kind
    {
        let all_uploaded = attachments
            .iter()
            .all(|attachment| matches!(attachment.upload, UploadState::Uploaded { .. }));
        if !all_uploaded {
            return Err(RunError::plain("attachmentsNotUploaded"));
        }

        let mut effective_revision = queued_revision.clone();
        let mut effective_snapshot = snapshot.clone();
        let mut setting_dependencies: Vec<(TurnConfiguration, Option<String>)> = Vec::new();
        for dependency_id in &operation.depends_on {
            if let Some(dependency) = journal
                .operations
                .iter()
                .find(|item| item.id == *dependency_id)
            {
                if matches!(dependency.state, OperationState::Completed) {
                    if let OperationKind::UpdateSettings {
                        configuration,
                        expected_revision,
                    } = &dependency.kind
                    {
                        setting_dependencies
                            .push((configuration.clone(), expected_revision.clone()));
                    }
                }
            }
        }
        for (configuration, revision) in setting_dependencies {
            if !configuration_satisfies(&configuration, snapshot) {
                let conflict = Conflict {
                    reason: "SETTINGS_DEPENDENCY_CHANGED".to_string(),
                    expected_revision: effective_revision.clone(),
                    observed_revision: revision,
                    expected_configuration: Some(snapshot.clone()),
                    observed_configuration: Some(configuration),
                };
                let mut next = journal.clone();
                let current = next
                    .operations
                    .iter()
                    .position(|item| item.id == operation_id)
                    .ok_or_else(|| RunError::plain("operationNotFound"))?;
                next.operations[current].updated_at = now;
                next.operations[current].state = OperationState::Conflict(conflict);
                next.operations[current].confirmed_at = None;
                return Err(RunError::committed(
                    OutboxError::new("settingsDependencyConflict"),
                    next,
                ));
            }
            effective_revision = revision;
            effective_snapshot = configuration;
        }
        if effective_revision
            .as_deref()
            .is_none_or(|revision| revision.trim().is_empty())
        {
            return Err(RunError::plain("revisionMissing"));
        }
        resolved_kind = OperationKind::SendMessage {
            text: text.clone(),
            snapshot: effective_snapshot.clone(),
            expected_revision: effective_revision,
            expected_turn_config: effective_snapshot,
            attachments: attachments.clone(),
            mode: *mode,
        };
    }

    for dependency_id in &operation.depends_on {
        let dependency = journal
            .operations
            .iter()
            .find(|item| item.id == *dependency_id)
            .ok_or_else(|| RunError::plain("operationNotFound"))?;
        if matches!(dependency.state, OperationState::Completed) {
            continue;
        }
        match &dependency.state {
            OperationState::Canceled
            | OperationState::Rejected { .. }
            | OperationState::Conflict(_) => {
                return Err(RunError::with_id("dependencyFailed", dependency_id.clone()));
            }
            _ => {
                return Err(RunError::with_id(
                    "dependencyNotComplete",
                    dependency_id.clone(),
                ));
            }
        }
    }

    let mut next = journal.clone();
    let current = next
        .operations
        .iter()
        .position(|item| item.id == operation_id && item.scope == scope)
        .ok_or_else(|| RunError::plain("operationNotFound"))?;
    let old = next.operations[current].clone();
    let updated = Operation {
        id: old.id,
        scope: old.scope,
        kind: resolved_kind,
        depends_on: old.depends_on,
        created_at: old.created_at,
        updated_at: now,
        submission_count: old.submission_count + 1,
        state: OperationState::Submitting,
        confirmed_at: None,
    };
    next.operations[current] = updated.clone();
    Ok((next, operation_to_json(&updated)))
}

fn confirm_unsubmitted(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    operation_id: String,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let index = operation_index(journal, &operation_id, &scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    if !matches!(
        journal.operations[index].state,
        OperationState::AwaitingConfirmation(ConfirmationReason::UnsubmittedLongerThan24Hours)
    ) {
        return Err(RunError::plain("operationNotReady"));
    }
    let mut next = journal.clone();
    let current = operation_index(&next, &operation_id, &scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let old = next.operations[current].clone();
    let updated = Operation {
        state: OperationState::Ready,
        updated_at: now,
        confirmed_at: Some(now),
        ..old
    };
    next.operations[current] = updated.clone();
    Ok((next, operation_to_json(&updated)))
}

fn record_host_result(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    operation_id: String,
    result: HostResult,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let index = operation_index(journal, &operation_id, &scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let operation = journal.operations[index].clone();

    let next_state = match result {
        HostResult::Accepted => {
            if !can_accept(&operation.state) {
                return Err(RunError {
                    error: transition_error(&operation.state),
                    committed: None,
                });
            }
            OperationState::Accepted
        }
        HostResult::Executing => {
            if !can_execute(&operation.state) {
                return Err(RunError {
                    error: transition_error(&operation.state),
                    committed: None,
                });
            }
            OperationState::Executing
        }
        HostResult::Completed => {
            if !can_complete(&operation.state) {
                return Err(RunError {
                    error: transition_error(&operation.state),
                    committed: None,
                });
            }
            OperationState::Completed
        }
        HostResult::Rejected { reason } => {
            if !can_receive_host_failure(&operation.state) {
                return Err(RunError {
                    error: transition_error(&operation.state),
                    committed: None,
                });
            }
            OperationState::Rejected { reason }
        }
        HostResult::ResponseLost => {
            if !can_lose_response(&operation.state) {
                return Err(RunError {
                    error: transition_error(&operation.state),
                    committed: None,
                });
            }
            OperationState::AwaitingQuery
        }
        HostResult::Conflict(conflict) => {
            if !can_receive_host_failure(&operation.state) {
                return Err(RunError {
                    error: transition_error(&operation.state),
                    committed: None,
                });
            }
            OperationState::Conflict(conflict)
        }
    };

    let mut next = journal.clone();
    let current = next
        .operations
        .iter()
        .position(|item| item.id == operation_id && item.scope == scope)
        .ok_or_else(|| RunError::plain("operationNotFound"))?;
    let old = next.operations[current].clone();
    next.operations[current] = Operation {
        id: old.id.clone(),
        scope: old.scope.clone(),
        kind: old.kind.clone(),
        depends_on: old.depends_on.clone(),
        created_at: old.created_at,
        updated_at: now,
        submission_count: old.submission_count,
        state: next_state.clone(),
        confirmed_at: None,
    };

    if let (OperationState::Conflict(conflict), OperationKind::UpdateSettings { .. }) =
        (&next_state, &old.kind)
    {
        let intent = next
            .intents
            .iter()
            .rev()
            .find(|intent| intent.scope == scope && intent.setting_operation_id == operation_id)
            .cloned();
        if let Some(intent) = intent {
            cascade_conflict(conflict, &intent, &mut next.operations, now);
        }
    }
    Ok((next, Value::Null))
}

fn record_settings_completion(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    operation_id: String,
    configuration: TurnConfiguration,
    revision: String,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    if revision.trim().is_empty() {
        return Err(RunError::plain("revisionMissing"));
    }
    let index = operation_index(journal, &operation_id, &scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let operation = journal.operations[index].clone();
    if !matches!(operation.kind, OperationKind::UpdateSettings { .. }) {
        return Err(RunError::plain("operationNotReady"));
    }
    match &operation.state {
        OperationState::Canceled
        | OperationState::Rejected { .. }
        | OperationState::Conflict(_) => return Err(RunError::plain("terminalOperation")),
        OperationState::LocalIntent
        | OperationState::Ready
        | OperationState::AwaitingConfirmation(_)
        | OperationState::Paused(_) => return Err(RunError::plain("operationNotReady")),
        OperationState::Submitting
        | OperationState::AwaitingQuery
        | OperationState::Accepted
        | OperationState::Executing
        | OperationState::Completed => {}
    }

    let mut next = journal.clone();
    let current = operation_index(&next, &operation_id, &scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let old = next.operations[current].clone();
    let updated = Operation {
        id: old.id,
        scope: old.scope,
        kind: OperationKind::UpdateSettings {
            configuration,
            expected_revision: Some(revision),
        },
        depends_on: old.depends_on,
        created_at: old.created_at,
        updated_at: now,
        submission_count: old.submission_count,
        state: OperationState::Completed,
        confirmed_at: None,
    };
    next.operations[current] = updated.clone();
    Ok((next, operation_to_json(&updated)))
}

fn update_queued_attachment(
    journal: &Journal,
    now: i64,
    scope: &SessionScope,
    message_id: &str,
    attachment_id: &str,
    state: UploadState,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let mut next = journal.clone();
    let index = next
        .operations
        .iter()
        .position(|operation| operation.id == message_id && operation.scope == *scope)
        .ok_or_else(|| RunError::plain("operationNotFound"))?;
    let old = next.operations[index].clone();
    let OperationKind::SendMessage {
        text,
        snapshot,
        expected_revision,
        expected_turn_config,
        mut attachments,
        mode,
    } = old.kind.clone()
    else {
        return Err(RunError::plain("attachmentNotFound"));
    };
    let attachment_index = attachments
        .iter()
        .position(|attachment| attachment.id == attachment_id)
        .ok_or_else(|| RunError::plain("attachmentNotFound"))?;
    attachments[attachment_index].upload = state;
    let updated = Operation {
        id: old.id,
        scope: old.scope,
        kind: OperationKind::SendMessage {
            text,
            snapshot,
            expected_revision,
            expected_turn_config,
            attachments,
            mode,
        },
        depends_on: old.depends_on,
        created_at: old.created_at,
        updated_at: now,
        submission_count: old.submission_count,
        state: old.state,
        confirmed_at: None,
    };
    next.operations[index] = updated.clone();
    Ok((next, operation_to_json(&updated)))
}

fn record_attachment_uploaded(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    message_id: String,
    attachment_id: String,
    reference: AttachmentRef,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let matched = journal
        .operations
        .iter()
        .find(|operation| operation.id == message_id && operation.scope == scope)
        .and_then(|operation| match &operation.kind {
            OperationKind::SendMessage { attachments, .. } => attachments
                .iter()
                .find(|attachment| attachment.id == attachment_id),
            _ => None,
        });
    match matched {
        Some(attachment) if attachment.kind == reference.kind => {}
        _ => return Err(RunError::plain("attachmentNotFound")),
    }
    let state = UploadState::Uploaded {
        attachment_id: reference.attachment_id,
        byte_size: reference.byte_size,
    };
    update_queued_attachment(journal, now, &scope, &message_id, &attachment_id, state)
}

fn resolve_permission_verification(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    generation: i64,
    verification: PermissionVerification,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let intent_index = journal
        .intents
        .iter()
        .rposition(|intent| intent.scope == scope && intent.generation == generation)
        .ok_or_else(|| RunError::plain("intentNotFound"))?;
    let intent = journal.intents[intent_index].clone();
    let settings = journal
        .operations
        .iter()
        .find(|operation| operation.id == intent.setting_operation_id && operation.scope == scope)
        .cloned()
        .ok_or_else(|| RunError::plain("operationNotFound"))?;
    if !matches!(
        settings.state,
        OperationState::Paused(PauseReason::PermissionVerificationRequired)
    ) {
        return Err(RunError::plain("invalidPermissionVerification"));
    }

    match verification {
        PermissionVerification::ConfirmedAtObserved(observed) => {
            let mut next = journal.clone();
            let current_settings = next
                .operations
                .iter()
                .position(|operation| operation.id == settings.id)
                .ok_or_else(|| RunError::plain("operationNotFound"))?;
            let old_settings = next.operations[current_settings].clone();
            next.operations[current_settings] = Operation {
                id: old_settings.id,
                scope: old_settings.scope,
                kind: OperationKind::UpdateSettings {
                    configuration: observed.configuration.clone(),
                    expected_revision: Some(observed.revision.clone()),
                },
                depends_on: old_settings.depends_on,
                created_at: old_settings.created_at,
                updated_at: now,
                submission_count: old_settings.submission_count,
                state: OperationState::Completed,
                confirmed_at: None,
            };

            for index in 0..next.operations.len() {
                let operation = &next.operations[index];
                if !intent.bound_message_ids.contains(&operation.id) {
                    continue;
                }
                let OperationKind::SendMessage {
                    text,
                    attachments,
                    mode,
                    ..
                } = &operation.kind
                else {
                    continue;
                };
                let text = text.clone();
                let attachments = attachments.clone();
                let mode = *mode;
                let old = next.operations[index].clone();
                next.operations[index] = Operation {
                    id: old.id,
                    scope: old.scope,
                    kind: OperationKind::SendMessage {
                        text,
                        snapshot: observed.configuration.clone(),
                        expected_revision: Some(observed.revision.clone()),
                        expected_turn_config: observed.configuration.clone(),
                        attachments,
                        mode,
                    },
                    depends_on: old.depends_on,
                    created_at: old.created_at,
                    updated_at: now,
                    submission_count: old.submission_count,
                    state: OperationState::Ready,
                    confirmed_at: None,
                };
            }

            let old_intent = next.intents[intent_index].clone();
            next.intents[intent_index] = SettingIntent {
                scope: old_intent.scope,
                generation: old_intent.generation,
                configuration: observed.configuration,
                permission_change: PermissionChange::Unchanged,
                setting_operation_id: old_intent.setting_operation_id,
                bound_message_ids: old_intent.bound_message_ids,
                created_at: old_intent.created_at,
                updated_at: now,
            };
            Ok((next, Value::Null))
        }
        PermissionVerification::Conflict(conflict) => {
            let mut next = journal.clone();
            let current = next
                .operations
                .iter()
                .position(|operation| operation.id == settings.id)
                .ok_or_else(|| RunError::plain("operationNotFound"))?;
            let old = next.operations[current].clone();
            next.operations[current] = Operation {
                id: old.id,
                scope: old.scope,
                kind: old.kind,
                depends_on: old.depends_on,
                created_at: old.created_at,
                updated_at: now,
                submission_count: old.submission_count,
                state: OperationState::Conflict(conflict.clone()),
                confirmed_at: None,
            };
            cascade_conflict(&conflict, &intent, &mut next.operations, now);
            Ok((next, Value::Null))
        }
    }
}

fn resolve_permission_action(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    operation_id: String,
    action: PermissionResolutionAction,
) -> Result<(Journal, Value), RunError> {
    if matches!(action, PermissionResolutionAction::Cancel) {
        return cancel(journal, now, scope, operation_id);
    }

    let mut next = journal.clone();
    let index = next
        .operations
        .iter()
        .position(|operation| operation.id == operation_id && operation.scope == scope)
        .ok_or_else(|| RunError::plain("operationNotFound"))?;
    let old = next.operations[index].clone();
    match &old.state {
        OperationState::Conflict(_) | OperationState::Paused(_) => {}
        _ => return Err(RunError::plain("invalidPermissionVerification")),
    }

    match &old.kind {
        OperationKind::UpdateSettings {
            configuration: local_configuration,
            ..
        } => {
            let (configuration, revision, adopted_state, accepted) = match &action {
                PermissionResolutionAction::AcceptObserved(observed) => (
                    observed.configuration.clone(),
                    observed.revision.clone(),
                    OperationState::Completed,
                    Some(observed.clone()),
                ),
                PermissionResolutionAction::KeepLocalAtObservedRevision(revision) => (
                    local_configuration.clone(),
                    revision.clone(),
                    OperationState::Ready,
                    None,
                ),
                PermissionResolutionAction::Cancel => unreachable!(),
            };
            if revision.trim().is_empty() {
                return Err(RunError::plain("revisionMissing"));
            }
            let replacement = Operation {
                id: old.id.clone(),
                scope: old.scope.clone(),
                kind: OperationKind::UpdateSettings {
                    configuration,
                    expected_revision: Some(revision.clone()),
                },
                depends_on: old.depends_on.clone(),
                created_at: old.created_at,
                updated_at: now,
                submission_count: old.submission_count,
                state: adopted_state,
                confirmed_at: None,
            };

            for message_index in 0..next.operations.len() {
                let message = next.operations[message_index].clone();
                if !message.depends_on.contains(&operation_id) {
                    continue;
                }
                let OperationKind::SendMessage {
                    text,
                    snapshot,
                    attachments,
                    mode,
                    ..
                } = &message.kind
                else {
                    continue;
                };
                let target_configuration = match &accepted {
                    Some(observed) => observed.configuration.clone(),
                    None => snapshot.clone(),
                };
                next.operations[message_index] = Operation {
                    id: message.id,
                    scope: message.scope,
                    kind: OperationKind::SendMessage {
                        text: text.clone(),
                        snapshot: target_configuration.clone(),
                        expected_revision: Some(revision.clone()),
                        expected_turn_config: target_configuration,
                        attachments: attachments.clone(),
                        mode: *mode,
                    },
                    depends_on: message.depends_on,
                    created_at: message.created_at,
                    updated_at: now,
                    submission_count: message.submission_count,
                    state: OperationState::Ready,
                    confirmed_at: None,
                };
            }

            if let Some(observed) = &accepted {
                for intent in next.intents.iter_mut() {
                    if intent.setting_operation_id == operation_id {
                        intent.configuration = observed.configuration.clone();
                        intent.permission_change = PermissionChange::Unchanged;
                        intent.updated_at = now;
                    }
                }
            }

            next.operations[index] = replacement.clone();
            Ok((next, operation_to_json(&replacement)))
        }
        OperationKind::SendMessage {
            text,
            snapshot,
            attachments,
            mode,
            ..
        } => {
            let (configuration, revision) = match &action {
                PermissionResolutionAction::AcceptObserved(observed) => {
                    (observed.configuration.clone(), observed.revision.clone())
                }
                PermissionResolutionAction::KeepLocalAtObservedRevision(revision) => {
                    (snapshot.clone(), revision.clone())
                }
                PermissionResolutionAction::Cancel => unreachable!(),
            };
            if revision.trim().is_empty() {
                return Err(RunError::plain("revisionMissing"));
            }
            let replacement = Operation {
                id: old.id.clone(),
                scope: old.scope.clone(),
                kind: OperationKind::SendMessage {
                    text: text.clone(),
                    snapshot: configuration.clone(),
                    expected_revision: Some(revision),
                    expected_turn_config: configuration,
                    attachments: attachments.clone(),
                    mode: *mode,
                },
                depends_on: old.depends_on.clone(),
                created_at: old.created_at,
                updated_at: now,
                submission_count: old.submission_count,
                state: OperationState::Ready,
                confirmed_at: None,
            };
            next.operations[index] = replacement.clone();
            Ok((next, operation_to_json(&replacement)))
        }
        OperationKind::CreateSession | OperationKind::StopRun { .. } => {
            Err(RunError::plain("invalidPermissionVerification"))
        }
    }
}

fn recover_unsubmitted(journal: &Journal, now: i64) -> Result<(Journal, Value), RunError> {
    let mut stale_ids = Vec::new();
    for operation in &journal.operations {
        if !operation.kind.is_message()
            || !operation.state.is_unsubmitted()
            || operation.confirmed_at.is_some()
            || now - operation.created_at < STALE_UNSUBMITTED_INTERVAL
        {
            continue;
        }
        stale_ids.push(operation.id.clone());
    }
    if stale_ids.is_empty() {
        return Ok((journal.clone(), Value::Array(Vec::new())));
    }
    let stale: HashSet<&str> = stale_ids.iter().map(String::as_str).collect();
    let mut next = journal.clone();
    for operation in next.operations.iter_mut() {
        if !stale.contains(operation.id.as_str()) || !operation.state.is_unsubmitted() {
            continue;
        }
        operation.state =
            OperationState::AwaitingConfirmation(ConfirmationReason::UnsubmittedLongerThan24Hours);
        operation.updated_at = now;
        operation.confirmed_at = None;
    }
    let result = Value::Array(stale_ids.into_iter().map(Value::String).collect());
    Ok((next, result))
}

fn cancel(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    operation_id: String,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let index = operation_index(journal, &operation_id, &scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    let operation = journal.operations[index].clone();
    match &operation.state {
        OperationState::Submitting
        | OperationState::AwaitingQuery
        | OperationState::Accepted
        | OperationState::Executing => return Err(RunError::plain("cannotCancelSubmitted")),
        OperationState::Completed | OperationState::Canceled => {
            return Err(RunError::plain("terminalOperation"))
        }
        OperationState::LocalIntent
        | OperationState::Ready
        | OperationState::Rejected { .. }
        | OperationState::Conflict(_)
        | OperationState::AwaitingConfirmation(_)
        | OperationState::Paused(_) => {}
    }

    let mut next = journal.clone();
    let current = next
        .operations
        .iter()
        .position(|item| item.id == operation_id && item.scope == scope)
        .ok_or_else(|| RunError::plain("operationNotFound"))?;
    let old = next.operations[current].clone();
    next.operations[current] = Operation {
        id: old.id.clone(),
        scope: old.scope.clone(),
        kind: old.kind.clone(),
        depends_on: old.depends_on.clone(),
        created_at: old.created_at,
        updated_at: now,
        submission_count: old.submission_count,
        state: OperationState::Canceled,
        confirmed_at: None,
    };

    if let OperationKind::SendMessage { text, .. } = &old.kind {
        let existing = latest_draft(&next.drafts, &scope).cloned();
        let draft_id = existing.as_ref().map_or_else(
            || format!("cancel-{operation_id}"),
            |draft| draft.id.clone(),
        );
        let create_operation_id = existing
            .as_ref()
            .and_then(|draft| draft.create_operation_id.clone())
            .or_else(|| {
                next.operations
                    .iter()
                    .find(|operation| operation.scope == scope && operation.kind.is_create())
                    .map(|operation| operation.id.clone())
            });
        let restored = Draft {
            id: draft_id,
            scope: scope.clone(),
            text: text.clone(),
            workspace_path: existing
                .as_ref()
                .and_then(|draft| draft.workspace_path.clone()),
            create_operation_id,
            created_at: existing.as_ref().map_or(now, |draft| draft.created_at),
            updated_at: now,
        };
        upsert_draft(&mut next.drafts, restored);
    }

    for dependent_index in 0..next.operations.len() {
        let dependent = next.operations[dependent_index].clone();
        if !dependent.depends_on.contains(&operation_id) {
            continue;
        }
        if !dependent.state.is_unsubmitted() {
            continue;
        }
        next.operations[dependent_index] = Operation {
            id: dependent.id,
            scope: dependent.scope,
            kind: dependent.kind,
            depends_on: dependent.depends_on,
            created_at: dependent.created_at,
            updated_at: now,
            submission_count: dependent.submission_count,
            state: OperationState::Paused(PauseReason::DependencyCanceled(operation_id.clone())),
            confirmed_at: None,
        };
    }
    let result = operation_to_json(&next.operations[current]);
    Ok((next, result))
}

fn request_stop(
    journal: &Journal,
    now: i64,
    scope: SessionScope,
    run_id: String,
    operation_id: String,
) -> Result<(Journal, Value), RunError> {
    require_valid_scope(&scope).map_err(|error| RunError {
        error,
        committed: None,
    })?;
    if scope.session_id.starts_with("draft-") {
        return Err(RunError::plain("operationNotReady"));
    }
    if journal
        .operations
        .iter()
        .any(|operation| operation.id == operation_id)
    {
        return Err(RunError::plain("duplicateIdentity"));
    }
    let operation = Operation {
        id: operation_id,
        scope,
        kind: OperationKind::StopRun { run_id },
        depends_on: Vec::new(),
        created_at: now,
        updated_at: now,
        submission_count: 0,
        state: OperationState::Ready,
        confirmed_at: None,
    };
    let mut next = journal.clone();
    next.operations.push(operation.clone());
    Ok((next, operation_to_json(&operation)))
}
