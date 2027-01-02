//! UniFFI surface for the account, pairing-route and attachment-upload rules.
//!
//! The pure rules live in `mizar-protocol::client_rules`. This module only
//! converts records/enums and holds the `UploadCore` mutex state machine.

use std::sync::Mutex;

use mizar_protocol as protocol;
use mizar_protocol::{parse_json, JsonValue, MizarError};

use crate::FfiError;

/// A failed account request.
#[derive(uniffi::Record, Clone, Debug, PartialEq, Eq)]
pub struct AccountErrorInfo {
    /// Documented code, or a local one for transport failures.
    pub code: String,
    /// HTTP status, or `0` when no HTTP answer arrived.
    pub status: i64,
    /// Human-readable message.
    pub message: String,
    /// Whether retrying the same request could succeed.
    pub retryable: bool,
    /// Whether the stored session should be cleared.
    pub requires_reauthentication: bool,
    /// Appeal address attached to a refusal, when one was sent.
    pub contact: Option<String>,
}

impl From<protocol::AccountErrorInfo> for AccountErrorInfo {
    fn from(value: protocol::AccountErrorInfo) -> Self {
        Self {
            code: value.code,
            status: value.status,
            message: value.message,
            retryable: value.retryable,
            requires_reauthentication: value.requires_reauthentication,
            contact: value.contact,
        }
    }
}

/// A host failure (`MizarError`): code, message and retryable flag.
#[derive(uniffi::Record, Clone, Debug, PartialEq, Eq)]
pub struct MizarErrorInfo {
    /// Raw code.
    pub code: String,
    /// Human-readable message.
    pub message: String,
    /// Whether retrying the same call could succeed.
    pub retryable: bool,
}

impl From<MizarError> for MizarErrorInfo {
    fn from(value: MizarError) -> Self {
        Self {
            code: value.code,
            message: value.message,
            retryable: value.retryable,
        }
    }
}

/// A device descriptor sent with login, register or Apple sign-in.
#[derive(uniffi::Record, Clone, Debug, PartialEq, Eq)]
pub struct AccountDevicePayloadInfo {
    /// Install id.
    pub id: String,
    /// Device name.
    pub name: String,
    /// Hardware model.
    pub model: String,
    /// Platform wire name.
    pub platform: String,
    /// App marketing version.
    pub app_version: String,
}

impl AccountDevicePayloadInfo {
    fn to_protocol(&self) -> protocol::AccountDevicePayload {
        protocol::AccountDevicePayload {
            id: self.id.clone(),
            name: self.name.clone(),
            model: self.model.clone(),
            platform: self.platform.clone(),
            app_version: self.app_version.clone(),
        }
    }
}

/// One way a pairing attempt can reach the computer.
#[derive(uniffi::Enum, Clone, Debug, PartialEq, Eq)]
pub enum PairingRouteInfo {
    /// Straight to `host:port`.
    Direct {
        /// Host and port.
        authority: String,
    },
    /// Through a reverse tunnel.
    Relay {
        /// Relay base URL including the room path.
        base_url: String,
    },
}

impl PairingRouteInfo {
    fn to_protocol(&self) -> protocol::PairingRoute {
        match self {
            Self::Direct { authority } => protocol::PairingRoute::Direct {
                authority: authority.clone(),
            },
            Self::Relay { base_url } => protocol::PairingRoute::Relay {
                base_url: base_url.clone(),
            },
        }
    }

    fn from_protocol(route: protocol::PairingRoute) -> Self {
        match route {
            protocol::PairingRoute::Direct { authority } => Self::Direct { authority },
            protocol::PairingRoute::Relay { base_url } => Self::Relay { base_url },
        }
    }
}

// MARK: - Account rules

pub(crate) fn account_is_host(base_url: &str, developer_relay: Option<&str>) -> bool {
    protocol::account_is_host(base_url, developer_relay)
}

pub(crate) fn account_request_base_url(
    base_url: &str,
    path: &str,
    developer_relay: Option<&str>,
) -> String {
    protocol::account_request_base_url(base_url, path, developer_relay)
}

pub(crate) fn account_request_url(
    base_url: &str,
    path: &str,
    developer_relay: Option<&str>,
) -> String {
    protocol::account_request_url(base_url, path, developer_relay)
}

pub(crate) fn account_join_path(base: &str, path: &str) -> String {
    protocol::append_path_component(base, path)
}

pub(crate) fn account_developer_relay_normalized(raw: Option<&str>) -> Option<String> {
    protocol::developer_relay_normalized(raw)
}

pub(crate) fn account_error_info(status: i64, body: &str) -> AccountErrorInfo {
    protocol::account_error_info(status, body).into()
}

pub(crate) fn account_status_is_success(status: i64) -> bool {
    protocol::account_status_is_success(status)
}

pub(crate) fn account_transport_error(message: &str, cancelled: bool) -> AccountErrorInfo {
    protocol::account_transport_error(message, cancelled).into()
}

pub(crate) fn account_cancelled_transport_error() -> AccountErrorInfo {
    protocol::account_cancelled_transport_error().into()
}

pub(crate) fn account_requires_reauthentication(code: &str, status: i64) -> bool {
    protocol::account_requires_reauthentication(code, status)
}

pub(crate) fn account_device_payload_json(device: &AccountDevicePayloadInfo) -> String {
    device.to_protocol().to_value().to_json()
}

pub(crate) fn account_register_body_json(
    username: &str,
    email: &str,
    password: &str,
    code: Option<&str>,
    device: &AccountDevicePayloadInfo,
) -> String {
    protocol::account_register_body(username, email, password, code, &device.to_protocol())
        .to_json()
}

pub(crate) fn account_email_body_json(email: &str) -> String {
    protocol::account_email_body(email).to_json()
}

pub(crate) fn account_reset_complete_body_json(
    email: &str,
    code: &str,
    password: &str,
    device: &AccountDevicePayloadInfo,
) -> String {
    protocol::account_reset_complete_body(email, code, password, &device.to_protocol()).to_json()
}

pub(crate) fn account_login_body_json(
    identifier: &str,
    password: &str,
    device: &AccountDevicePayloadInfo,
) -> String {
    protocol::account_login_body(identifier, password, &device.to_protocol()).to_json()
}

pub(crate) fn account_apple_body_json(
    identity_token: &str,
    nonce: &str,
    device: &AccountDevicePayloadInfo,
    full_name: Option<&str>,
) -> String {
    protocol::account_apple_body(identity_token, nonce, &device.to_protocol(), full_name).to_json()
}

pub(crate) fn account_connect_body_json(device_id: &str, engine: Option<&str>) -> String {
    protocol::account_connect_body(device_id, engine).to_json()
}

pub(crate) fn account_bootstrap_read_body_json(device_id: &str, engine: &str) -> String {
    protocol::account_bootstrap_read_body(device_id, engine).to_json()
}

pub(crate) fn account_redeem_body_json(code: &str) -> String {
    protocol::account_redeem_body(code).to_json()
}

pub(crate) fn account_delete_body_json() -> String {
    protocol::account_delete_body().to_json()
}

pub(crate) fn account_app_store_transaction_body_json(signed_transaction: &str) -> String {
    protocol::account_app_store_transaction_body(signed_transaction).to_json()
}

pub(crate) fn account_app_store_sync_body_json(signed_transactions: &[String]) -> String {
    protocol::account_app_store_sync_body(signed_transactions).to_json()
}

pub(crate) fn account_app_store_sync_validation(
    transaction_count: u32,
) -> Option<AccountErrorInfo> {
    protocol::account_app_store_sync_validation(transaction_count as usize).map(Into::into)
}

pub(crate) fn account_survey_submit_body_json(
    survey_id: &str,
    answers_json: &str,
) -> Result<String, FfiError> {
    let parsed = parse_json(answers_json).map_err(|_| FfiError::BadPayload)?;
    let JsonValue::Array(answers) = parsed else {
        return Err(FfiError::BadPayload);
    };
    Ok(protocol::account_survey_submit_body(survey_id, answers).to_json())
}

pub(crate) fn account_bootstrap_read_validation(answer_json: &str) -> Option<AccountErrorInfo> {
    let value = match parse_json(answer_json) {
        Ok(value @ JsonValue::Object(_)) => value,
        _ => return Some(protocol::account_unreadable_response_error().into()),
    };
    protocol::account_bootstrap_read_validation(&value).map(Into::into)
}

pub(crate) fn account_desktop_directory_validation(result_json: &str) -> Option<AccountErrorInfo> {
    let value = match parse_json(result_json) {
        Ok(value @ JsonValue::Object(_)) => value,
        _ => return Some(protocol::account_unreadable_response_error().into()),
    };
    protocol::account_desktop_directory_validation(&value).map(Into::into)
}

pub(crate) fn account_device_removal_validation(result_json: &str) -> Option<AccountErrorInfo> {
    let value = match parse_json(result_json) {
        Ok(value @ JsonValue::Object(_)) => value,
        _ => return Some(protocol::account_unreadable_response_error().into()),
    };
    protocol::account_device_removal_validation(&value).map(Into::into)
}

pub(crate) fn account_plan_wire(raw: Option<&str>) -> String {
    protocol::account_plan_wire(raw).to_string()
}

pub(crate) fn account_avatar_kind_wire(raw: Option<&str>) -> String {
    protocol::account_avatar_kind_wire(raw).to_string()
}

pub(crate) fn account_display_initials(initials: &str, username: &str) -> String {
    protocol::account_display_initials(initials, username)
}

pub(crate) fn account_device_is_mobile(platform: &str) -> bool {
    protocol::account_device_is_mobile(platform)
}

pub(crate) fn account_desktop_is_mobile(platform: &str) -> bool {
    protocol::account_desktop_is_mobile(platform)
}

pub(crate) fn account_desktop_is_member(platform: &str, device_kind: Option<&str>) -> bool {
    protocol::account_desktop_is_member(platform, device_kind)
}

pub(crate) fn account_notice_is_device_limit(code: &str) -> bool {
    protocol::account_notice_is_device_limit(code)
}

pub(crate) fn account_paid_via_app_store(sources: &[String]) -> bool {
    protocol::account_paid_via_app_store(sources)
}

pub(crate) fn account_paid_via_invite(sources: &[String]) -> bool {
    protocol::account_paid_via_invite(sources)
}

pub(crate) fn account_uuid_valid(id: &str) -> bool {
    protocol::account_uuid_valid(id)
}

// MARK: - Pairing rules

pub(crate) fn pairing_routes(
    authority: Option<&str>,
    base_url: Option<&str>,
) -> Vec<PairingRouteInfo> {
    protocol::pairing_routes_plan(authority, base_url)
        .into_iter()
        .map(PairingRouteInfo::from_protocol)
        .collect()
}

pub(crate) fn pairing_route_timeout_seconds(route: &PairingRouteInfo) -> i64 {
    i64::from(route.to_protocol().timeout_seconds())
}

pub(crate) fn pairing_route_is_relay(route: &PairingRouteInfo) -> bool {
    route.to_protocol().is_relay()
}

pub(crate) fn pairing_route_address(route: &PairingRouteInfo) -> String {
    route.to_protocol().address().to_string()
}

pub(crate) fn pairing_route_description(route: &PairingRouteInfo) -> String {
    route.to_protocol().description()
}

pub(crate) fn pairing_route_url(route: &PairingRouteInfo, path: &str) -> Option<String> {
    route.to_protocol().url(path).ok()
}

pub(crate) fn pairing_route_pair_url(route: &PairingRouteInfo) -> Option<String> {
    route.to_protocol().pair_url().ok()
}

pub(crate) fn pairing_route_bad_authority_error(route: &PairingRouteInfo) -> MizarErrorInfo {
    route.to_protocol().bad_authority_error().into()
}

pub(crate) fn pairing_single_route(
    authority: Option<&str>,
    base_url: Option<&str>,
) -> Option<PairingRouteInfo> {
    protocol::pairing_single_route(authority, base_url)
        .ok()
        .map(PairingRouteInfo::from_protocol)
}

pub(crate) fn pairing_single_route_error(
    authority: Option<&str>,
    base_url: Option<&str>,
) -> MizarErrorInfo {
    protocol::pairing_single_route_error(authority, base_url).into()
}

pub(crate) fn pairing_plan_empty_error() -> MizarErrorInfo {
    protocol::pairing_plan_empty_error().into()
}

pub(crate) fn pairing_should_fall_through(host_answered: bool) -> bool {
    protocol::pairing_should_fall_through(host_answered)
}

pub(crate) fn pairing_failure(status: i64, body: &str) -> MizarErrorInfo {
    protocol::pairing_failure(status, body).into()
}

pub(crate) fn pairing_describe_status(status: i64) -> String {
    protocol::pairing_describe_status(status)
}

pub(crate) fn pairing_hello_failure(status: i64) -> MizarErrorInfo {
    protocol::pairing_hello_failure(status).into()
}

pub(crate) fn pairing_unreachable_error() -> MizarErrorInfo {
    protocol::pairing_unreachable_error().into()
}

// MARK: - Attachment upload

/// What kind of attachment this is.
#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentKindInfo {
    /// A photo, normalised before upload.
    Image,
    /// Any file.
    File,
}

impl AttachmentKindInfo {
    fn to_protocol(self) -> protocol::AttachmentKind {
        match self {
            Self::Image => protocol::AttachmentKind::Image,
            Self::File => protocol::AttachmentKind::File,
        }
    }

    fn from_protocol(kind: protocol::AttachmentKind) -> Self {
        match kind {
            protocol::AttachmentKind::Image => Self::Image,
            protocol::AttachmentKind::File => Self::File,
        }
    }
}

/// The host's record of a finished attachment.
#[derive(uniffi::Record, Clone, Debug, PartialEq, Eq)]
pub struct AttachmentRefInfo {
    /// Host attachment id.
    pub attachment_id: String,
    /// Image or file.
    pub kind: AttachmentKindInfo,
    /// Stored file name.
    pub name: String,
    /// Media type.
    pub media_type: String,
    /// Stored byte size.
    pub byte_size: i64,
}

impl From<protocol::AttachmentRef> for AttachmentRefInfo {
    fn from(value: protocol::AttachmentRef) -> Self {
        Self {
            attachment_id: value.attachment_id,
            kind: AttachmentKindInfo::from_protocol(value.kind),
            name: value.name,
            media_type: value.media_type,
            byte_size: value.byte_size,
        }
    }
}

/// One protocol call the shell must perform.
#[derive(uniffi::Record, Clone, Debug, PartialEq, Eq)]
pub struct UploadCallInfo {
    /// Wire method name, e.g. `upload.begin`.
    pub method: String,
    /// Payload object as JSON text.
    pub payload_json: String,
}

impl From<protocol::UploadCall> for UploadCallInfo {
    fn from(value: protocol::UploadCall) -> Self {
        Self {
            method: value.method.to_string(),
            payload_json: value.payload_json(),
        }
    }
}

/// One step produced by `UploadCore`.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct UploadStepInfo {
    /// Next call to perform, when there is one.
    pub call: Option<UploadCallInfo>,
    /// Progress fractions to report (usually one chunk boundary).
    pub progress: Vec<f64>,
    /// Present once `upload.finish` succeeds.
    pub attachment: Option<AttachmentRefInfo>,
    /// Present once the upload terminally fails.
    pub error: Option<MizarErrorInfo>,
}

impl From<protocol::UploadStep> for UploadStepInfo {
    fn from(value: protocol::UploadStep) -> Self {
        Self {
            call: value.call.map(UploadCallInfo::from),
            progress: value.progress,
            attachment: value.attachment.map(AttachmentRefInfo::from),
            error: value.error.map(MizarErrorInfo::from),
        }
    }
}

/// The chunked attachment upload state machine.
///
/// A thin shell adapter:
/// 1. constructs `UploadCore` with the file metadata and bytes;
/// 2. reads `pendingCall()` and performs that bridge method;
/// 3. feeds the JSON result to `handleResult` (or a host failure to
///    `handleFailure`);
/// 4. repeats while the returned step has a `call`, reporting `progress` and
///    finishing on `attachment` or `error`.
#[derive(uniffi::Object)]
pub struct UploadCore {
    inner: Mutex<protocol::UploadSequencer>,
}

#[uniffi::export]
impl UploadCore {
    /// Create a sequencer awaiting `upload.begin`.
    #[uniffi::constructor]
    pub fn new(
        session_id: String,
        kind: AttachmentKindInfo,
        name: String,
        media_type: String,
        data: Vec<u8>,
    ) -> Self {
        Self {
            inner: Mutex::new(protocol::UploadSequencer::new(
                session_id,
                kind.to_protocol(),
                name,
                media_type,
                data,
            )),
        }
    }

    /// The protocol's default chunk size (131072 bytes).
    pub fn default_chunk_bytes(&self) -> u64 {
        protocol::UPLOAD_CHUNK_BYTES as u64
    }

    /// The call currently awaiting an answer, or null when terminal.
    pub fn pending_call(&self) -> Option<UploadCallInfo> {
        lock(&self.inner).pending_call().map(UploadCallInfo::from)
    }

    /// Feed the JSON result of the pending call. `null`/`None` means no result.
    pub fn handle_result(&self, result_json: Option<String>) -> Result<UploadStepInfo, FfiError> {
        let mut inner = lock(&self.inner);
        if inner.pending_method().is_none() {
            return Err(FfiError::BadPayload);
        }
        Ok(inner.handle_result(result_json.as_deref()).into())
    }

    /// Feed a failure from the pending call. `method` must name that call.
    pub fn handle_failure(
        &self,
        method: String,
        code: String,
        message: String,
        retryable: bool,
    ) -> Result<UploadStepInfo, FfiError> {
        let mut inner = lock(&self.inner);
        if inner.pending_method() != Some(method.as_str()) {
            return Err(FfiError::BadPayload);
        }
        Ok(inner
            .handle_failure(MizarError::new(code, message, retryable))
            .into())
    }

    /// Whether the upload produced its attachment record.
    pub fn is_finished(&self) -> bool {
        lock(&self.inner).is_finished()
    }

    /// Whether the upload terminally failed.
    pub fn is_failed(&self) -> bool {
        lock(&self.inner).is_failed()
    }

    /// Whether the upload is finished or failed.
    pub fn is_terminal(&self) -> bool {
        lock(&self.inner).is_terminal()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> AccountDevicePayloadInfo {
        AccountDevicePayloadInfo {
            id: "install-1".to_string(),
            name: "iPhone".to_string(),
            model: "iPhone18,1".to_string(),
            platform: "ios".to_string(),
            app_version: "0.9.2".to_string(),
        }
    }

    #[test]
    fn account_wrappers_convert_errors_and_bodies() {
        let error = account_error_info(
            401,
            r#"{"error":"SESSION_REVOKED","message":"This device was signed out."}"#,
        );
        assert_eq!(error.code, "SESSION_REVOKED");
        assert!(error.requires_reauthentication);
        assert!(!error.retryable);

        let body = account_login_body_json("a@b.com", "pw", &device());
        let parsed = parse_json(&body).expect("json");
        assert_eq!(
            parsed.get("identifier").and_then(JsonValue::as_str),
            Some("a@b.com")
        );
        assert!(parsed.get("username").is_none());
        let device_json = parse_json(&account_device_payload_json(&device())).expect("json");
        assert_eq!(
            device_json.get("appVersion").and_then(JsonValue::as_str),
            Some("0.9.2")
        );
        assert!(account_is_host(
            "https://dshmizar-1.shirazu-nagisa.com/account/v1",
            None
        ));
        assert_eq!(
            account_request_base_url(
                protocol::ACCOUNT_PRODUCTION_BASE_URL,
                "connect",
                Some(protocol::DEVELOPER_RELAY_DEFAULT_BASE_URL),
            ),
            "https://dshmizar-1.shirazu-nagisa.com/lab/account/v1"
        );
        assert!(account_app_store_sync_validation(0).is_some());
        assert!(account_survey_submit_body_json("s1", "{}").is_err());
        assert!(account_survey_submit_body_json(
            "s1",
            r#"[{"questionId":"useful","value":"yes"}]"#
        )
        .is_ok());
        let legacy =
            account_bootstrap_read_validation(r#"{"room":"R","token":"t"}"#).expect("rejected");
        assert_eq!(legacy.code, "MALFORMED_RESPONSE");
        assert_eq!(account_display_initials("", "minimal"), "M");
        assert!(account_desktop_is_member("macos", None));
    }

    #[test]
    fn pairing_wrappers_plan_and_failures() {
        let direct = "10.0.0.5:19390";
        let relay = "https://relay.example.com/r/ABCD";
        let routes = pairing_routes(Some(direct), Some(relay));
        assert_eq!(
            routes,
            vec![
                PairingRouteInfo::Direct {
                    authority: direct.to_string()
                },
                PairingRouteInfo::Relay {
                    base_url: relay.to_string()
                }
            ]
        );
        assert_eq!(pairing_route_timeout_seconds(&routes[0]), 6);
        assert_eq!(pairing_route_timeout_seconds(&routes[1]), 20);
        assert_eq!(
            pairing_route_pair_url(&routes[0]).as_deref(),
            Some("http://10.0.0.5:19390/mizar/v1/pair")
        );
        assert_eq!(
            pairing_route_pair_url(&routes[1]).as_deref(),
            Some("https://relay.example.com/r/ABCD/mizar/v1/pair")
        );
        assert_eq!(
            pairing_route_description(&routes[0]),
            "direct 10.0.0.5:19390"
        );
        assert!(pairing_route_is_relay(&routes[1]));
        assert!(!pairing_route_is_relay(&routes[0]));
        assert!(pairing_should_fall_through(false));
        assert!(!pairing_should_fall_through(true));
        let failure = pairing_failure(401, r#"{"error":"PAIRING_CODE_INVALID"}"#);
        assert_eq!(failure.code, "PAIRING_CODE_INVALID");
        assert!(failure.message.contains("not right"));
        assert!(!failure.retryable);
        let empty = pairing_plan_empty_error();
        assert_eq!(empty.code, "BAD_AUTHORITY");
        let single = pairing_single_route(None, None);
        assert!(single.is_none());
        let err = pairing_single_route_error(None, None);
        assert_eq!(err.code, "BAD_AUTHORITY");
    }

    #[test]
    fn upload_core_runs_the_swift_chunking_sequence() {
        let core = UploadCore::new(
            "s-1".to_string(),
            AttachmentKindInfo::Image,
            "photo.jpg".to_string(),
            "image/jpeg".to_string(),
            vec![0xAB; 300_000],
        );
        assert_eq!(core.default_chunk_bytes(), 131_072);
        let begin = core.pending_call().expect("begin");
        assert_eq!(begin.method, "upload.begin");
        let payload = parse_json(&begin.payload_json).expect("json");
        assert_eq!(
            payload.get("byteSize").and_then(JsonValue::as_i64),
            Some(300_000)
        );
        assert_eq!(
            payload.get("kind").and_then(JsonValue::as_str),
            Some("image")
        );
        let mut step = core
            .handle_result(Some(
                r#"{"uploadId":"up-1","chunkBytes":131072}"#.to_string(),
            ))
            .expect("begin result");
        let mut chunk_count = 0;
        let mut progress = Vec::new();
        let mut attachment = None;
        while let Some(call) = step.call.clone() {
            match call.method.as_str() {
                "upload.chunk" => {
                    let payload = parse_json(&call.payload_json).expect("json");
                    let index = payload
                        .get("index")
                        .and_then(JsonValue::as_i64)
                        .expect("index");
                    assert_eq!(index, chunk_count);
                    chunk_count += 1;
                    step = core
                        .handle_result(Some(format!(r#"{{"received":{}}}"#, index + 1)))
                        .expect("chunk result");
                }
                "upload.finish" => {
                    step = core
                        .handle_result(Some(
                            r#"{"attachmentId":"att-1","kind":"image","name":"photo.jpg","mediaType":"image/jpeg","byteSize":300000}"#.to_string(),
                        ))
                        .expect("finish result");
                }
                other => panic!("unexpected {other}"),
            }
            progress.extend(step.progress.clone());
            if let Some(done) = step.attachment.clone() {
                attachment = Some(done);
            }
        }
        assert_eq!(chunk_count, 3);
        assert_eq!(progress.len(), 4);
        assert!(progress.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(progress.last().copied(), Some(1.0));
        // The finish success step carries its own 1.0 progress.
        let done = attachment.expect("attachment");
        assert_eq!(done.attachment_id, "att-1");
        assert_eq!(done.kind, AttachmentKindInfo::Image);
        assert!(core.is_finished());
        assert!(!core.is_failed());
        assert!(core.is_terminal());
        assert!(core.pending_call().is_none());
        assert!(core.handle_result(None).is_err());
    }

    #[test]
    fn upload_core_aborts_and_keeps_the_first_error() {
        let core = UploadCore::new(
            "s-1".to_string(),
            AttachmentKindInfo::Image,
            "photo.jpg".to_string(),
            "image/jpeg".to_string(),
            vec![1u8; 200_000],
        );
        let _ = core
            .handle_result(Some(
                r#"{"uploadId":"up-1","chunkBytes":131072}"#.to_string(),
            ))
            .expect("begin");
        assert_eq!(
            core.handle_failure(
                "upload.chunk".to_string(),
                "UPLOAD_BAD_CHUNK".to_string(),
                "nope".to_string(),
                false,
            )
            .expect("chunk failure")
            .call
            .expect("abort call")
            .method,
            "upload.abort"
        );
        let done = core
            .handle_failure(
                "upload.abort".to_string(),
                "NETWORK".to_string(),
                "closed".to_string(),
                true,
            )
            .expect("abort failure");
        assert!(done.call.is_none());
        let error = done.error.expect("first error");
        assert_eq!(error.code, "UPLOAD_BAD_CHUNK");
        assert_eq!(error.message, "nope");
        assert!(core.is_failed());

        let begin_refused = UploadCore::new(
            "s-1".to_string(),
            AttachmentKindInfo::File,
            "a.bin".to_string(),
            "application/octet-stream".to_string(),
            vec![2u8; 10],
        );
        let step = begin_refused
            .handle_failure(
                "upload.begin".to_string(),
                "NOT_IMPLEMENTED".to_string(),
                "method not implemented".to_string(),
                false,
            )
            .expect("begin failure");
        assert!(step.call.is_none());
        assert_eq!(step.error.expect("error").code, "NOT_IMPLEMENTED");
        assert!(begin_refused.pending_call().is_none());
    }

    #[test]
    fn upload_core_rejects_mismatched_methods_and_bad_ack_aborts() {
        let core = UploadCore::new(
            "s-1".to_string(),
            AttachmentKindInfo::Image,
            "photo.jpg".to_string(),
            "image/jpeg".to_string(),
            vec![1u8; 200_000],
        );
        assert!(core
            .handle_failure(
                "upload.chunk".to_string(),
                "X".to_string(),
                "wrong method".to_string(),
                false,
            )
            .is_err());
        let _ = core
            .handle_result(Some(
                r#"{"uploadId":"up-1","chunkBytes":131072}"#.to_string(),
            ))
            .expect("begin");
        let step = core
            .handle_result(Some(r#"{"received":99}"#.to_string()))
            .expect("bad ack");
        assert_eq!(step.call.expect("abort").method, "upload.abort");
        let done = core
            .handle_result(Some(r#"{"aborted":true}"#.to_string()))
            .expect("abort");
        let error = done.error.expect("error");
        assert_eq!(error.code, "UPLOAD_BAD_CHUNK");
        assert_eq!(
            error.message,
            "the host acknowledged chunk 99 after chunk 0"
        );
    }
}
