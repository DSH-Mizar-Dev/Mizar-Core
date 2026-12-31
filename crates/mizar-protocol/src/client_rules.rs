//! Platform-free client rules ported from iOS `MizarKit`.
//!
//! Three independent groups live here:
//!
//! - account route selection, request bodies, error classification and model
//!   computed properties from `AccountClient.swift`, `AccountModels.swift`,
//!   `AccountDesktop.swift` and `DeveloperRelay.swift`;
//! - pairing route planning, URL construction and failure mapping from
//!   `PairingRoute.swift` and `PairingClient.swift`;
//! - the chunked attachment upload sequencer from `AttachmentUploader.swift`.
//!
//! Nothing in this module performs I/O, networking, keychain access or file
//! system work. The shell still owns transports and storage.

use std::collections::BTreeMap;

use crate::dial::{http_url, is_usable_base_url, relay_http_url};
use crate::envelope::MizarError;
use crate::json::{parse_json, JsonValue};
use crate::wire::HTTP_PREFIX;

// MARK: - Account constants

/// Where the account API lives in production.
pub const ACCOUNT_PRODUCTION_BASE_URL: &str = "https://dshmizar-1.shirazu-nagisa.com/account/v1";
/// Host that owns the account store.
pub const ACCOUNT_HOST: &str = "dshmizar-1.shirazu-nagisa.com";
/// The built-in lab developer relay.
pub const DEVELOPER_RELAY_DEFAULT_BASE_URL: &str = "https://dshmizar-1.shirazu-nagisa.com/lab";
/// Account paths whose live state may follow the developer relay.
pub const ACCOUNT_LIVE_DESKTOP_PATHS: &[&str] = &["desktops", "connect", "bootstrap-read"];

fn json_string(value: &str) -> JsonValue {
    JsonValue::String(value.to_string())
}

// MARK: - Account URL rules

#[derive(Debug, Clone)]
struct ParsedUrl<'a> {
    scheme: String,
    host: String,
    port: Option<&'a str>,
    path: &'a str,
    has_userinfo: bool,
}

/// Parse an absolute URL enough for the account and developer-relay rules.
fn parse_url(value: &str) -> Option<ParsedUrl<'_>> {
    let trimmed = value.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
    {
        return None;
    }
    let without_fragment = rest.split_once('#').map(|(head, _)| head).unwrap_or(rest);
    let without_query = without_fragment
        .split_once('?')
        .map(|(head, _)| head)
        .unwrap_or(without_fragment);
    let (authority, path) = match without_query.find('/') {
        Some(index) => (&without_query[..index], &without_query[index..]),
        None => (without_query, ""),
    };
    if authority.is_empty() {
        return None;
    }
    let (has_userinfo, host_and_port) = match authority.rsplit_once('@') {
        Some((_, host)) => (true, host),
        None => (false, authority),
    };
    let (host, port) = if let Some(rest) = host_and_port.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        if host.is_empty() {
            return None;
        }
        let remainder = &rest[end + 1..];
        let port = if remainder.is_empty() {
            None
        } else {
            let port = remainder.strip_prefix(':')?;
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            Some(port)
        };
        (host.to_string(), port)
    } else {
        let mut parts = host_and_port.split(':');
        let host = parts.next().unwrap_or("");
        let port = parts.next();
        if parts.next().is_some() || host.is_empty() {
            return None;
        }
        if let Some(port) = port {
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
        }
        (host.to_string(), port)
    };
    if host.is_empty() || host.chars().any(char::is_whitespace) {
        return None;
    }
    Some(ParsedUrl {
        scheme: scheme.to_ascii_lowercase(),
        host: host.to_ascii_lowercase(),
        port,
        path,
        has_userinfo,
    })
}

/// The scheme-and-host origin of a URL, lowercased, without a trailing slash.
pub fn canonical_origin(value: &str) -> Option<String> {
    let parsed = parse_url(value)?;
    if parsed.scheme != "https" && parsed.scheme != "http" {
        return None;
    }
    let host = if parsed.host.contains(':') && !parsed.host.starts_with('[') {
        format!("[{}]", parsed.host)
    } else {
        parsed.host
    };
    match parsed.port {
        Some(port) => Some(format!("{}://{}:{}", parsed.scheme, host, port)),
        None => Some(format!("{}://{}", parsed.scheme, host)),
    }
}

/// Parse and clean a developer relay base URL.
///
/// Mirrors `DeveloperRelay.normalized`: `http(s)` with a host, no credentials,
/// query or fragment dropped, scheme lowercased, trailing slashes removed.
pub fn developer_relay_normalized(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || !is_usable_base_url(trimmed) {
        return None;
    }
    let parsed = parse_url(trimmed)?;
    if parsed.has_userinfo {
        return None;
    }
    let mut path = parsed.path.trim_end_matches('/').to_string();
    if path == "/" {
        path.clear();
    }
    let host = if parsed.host.contains(':') && !parsed.host.starts_with('[') {
        format!("[{}]", parsed.host)
    } else {
        parsed.host.clone()
    };
    let authority = match parsed.port {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    Some(format!("{}://{authority}{path}", parsed.scheme))
}

/// Whether a relay origin may be offered the account session token.
pub fn account_is_host(base_url: &str, developer_relay: Option<&str>) -> bool {
    let Some(parsed) = parse_url(base_url) else {
        return false;
    };
    if parsed.host.eq_ignore_ascii_case(ACCOUNT_HOST) {
        return true;
    }
    let Some(developer_relay) = developer_relay else {
        return false;
    };
    let Some(developer_origin) = canonical_origin(developer_relay) else {
        return false;
    };
    let Some(origin) = canonical_origin(base_url) else {
        return false;
    };
    origin == developer_origin
}

/// The account request base URL before the route path is appended.
///
/// Only the production client asking for a live desktop path follows the
/// enabled built-in lab relay. Everything else stays on the supplied base.
pub fn account_request_base_url(
    base_url: &str,
    path: &str,
    developer_relay: Option<&str>,
) -> String {
    if base_url != ACCOUNT_PRODUCTION_BASE_URL || !ACCOUNT_LIVE_DESKTOP_PATHS.contains(&path) {
        return base_url.to_string();
    }
    let Some(developer_relay) = developer_relay else {
        return base_url.to_string();
    };
    if developer_relay_normalized(Some(developer_relay)).as_deref()
        != Some(DEVELOPER_RELAY_DEFAULT_BASE_URL)
    {
        return base_url.to_string();
    }
    append_path_component(
        &append_path_component(DEVELOPER_RELAY_DEFAULT_BASE_URL, "account"),
        "v1",
    )
}

/// Join one route below a base URL without producing a double slash.
pub fn append_path_component(base: &str, path: &str) -> String {
    let base = base.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    if path.is_empty() {
        return base.to_string();
    }
    format!("{base}/{path}")
}

/// Full account request URL for one route.
pub fn account_request_url(base_url: &str, path: &str, developer_relay: Option<&str>) -> String {
    let base = account_request_base_url(base_url, path, developer_relay);
    append_path_component(&base, path)
}

// MARK: - Account errors

/// A failed account request, mirroring Swift `AccountError`.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// Appeal address attached to a refusal.
    pub contact: Option<String>,
}

impl AccountErrorInfo {
    /// Whether retrying later is the right advice.
    pub fn is_transient(&self) -> bool {
        self.retryable
    }
}

/// Whether a successful HTTP status carries a usable answer.
///
/// A 204 is treated as a refusal by `AccountClient.send`, matching Swift.
pub fn account_status_is_success(status: i64) -> bool {
    (200..300).contains(&status) && status != 204
}

/// Whether an account session behind this error is gone.
pub fn account_requires_reauthentication(code: &str, status: i64) -> bool {
    status == 401
        || code == "UNAUTHENTICATED"
        || code == "SESSION_REVOKED"
        || code == "ACCOUNT_DISABLED"
}

/// Wrap a transport failure as a network account error.
pub fn account_transport_error(message: &str, cancelled: bool) -> AccountErrorInfo {
    AccountErrorInfo {
        code: "NETWORK".to_string(),
        status: 0,
        message: message.to_string(),
        retryable: !cancelled,
        requires_reauthentication: false,
        contact: None,
    }
}

/// The fixed cancellation message `AccountError.transport(CancellationError)` uses.
pub fn account_cancelled_transport_error() -> AccountErrorInfo {
    account_transport_error("The request was cancelled.", true)
}

fn account_default_code(status: i64) -> &'static str {
    match status {
        400 => "INVALID_INPUT",
        401 => "UNAUTHENTICATED",
        403 => "ACCOUNT_DISABLED",
        404 => "MALFORMED_RESPONSE",
        429 => "RATE_LIMITED",
        _ if status >= 500 => "INTERNAL",
        _ => "INVALID_INPUT",
    }
}

fn account_is_retryable(code: &str, status: i64) -> bool {
    match code {
        "RATE_LIMITED" | "INTERNAL" | "APPLE_UNAVAILABLE" | "APPSTORE_UNAVAILABLE" => true,
        _ => status >= 500,
    }
}

fn account_default_message(code: &str, status: i64) -> String {
    let message = match code {
        "INVALID_INPUT" => "The account server could not accept those details.",
        "UNAUTHENTICATED" => "Sign in again to continue.",
        "SESSION_REVOKED" => "This device was signed out. Sign in again.",
        "ACCOUNT_DISABLED" => "This account has been disabled.",
        "USERNAME_TAKEN" => "That username is already taken.",
        "EMAIL_TAKEN" => "That email already has an account.",
        "RATE_LIMITED" => "Too many attempts. Wait a moment and try again.",
        "EMAIL_VERIFICATION_REQUIRED" => "Enter the code that was emailed to you.",
        "VERIFICATION_INVALID" => "That code is not right.",
        "VERIFICATION_EXPIRED" => "That code has expired. Send a new one.",
        "VERIFICATION_ATTEMPTS" => "Too many attempts. Send a new code.",
        "MAIL_UNAVAILABLE" => "The mail service is unavailable right now.",
        "APPLE_TOKEN_INVALID" => "Apple could not verify this sign-in. Try again.",
        "APPLE_UNAVAILABLE" => "Sign in with Apple is unavailable right now.",
        "INVITE_INVALID" => "That invite code is not valid.",
        "INVITE_EXPIRED" => "That invite code has expired.",
        "INVITE_USED_UP" => "That invite code has been used up.",
        "SELF_DEVICE" => "This device cannot be removed.",
        "NO_SUCH_DEVICE" => "That device is no longer on the account.",
        "APPSTORE_TOKEN_INVALID" => "The App Store receipt could not be verified.",
        "APPSTORE_PRODUCT_MISMATCH" => "That subscription is not the one this app offers.",
        "APPSTORE_ACCOUNT_MISMATCH" => "This subscription is linked to another account.",
        "APPSTORE_TRANSACTION_REVOKED" => "That App Store transaction was revoked or refunded.",
        "APPSTORE_UNAVAILABLE" => "App Store verification is unavailable right now.",
        "INTERNAL" => "The account server had a problem. Try again shortly.",
        "NETWORK" => "The account server could not be reached.",
        _ => return format!("The account server answered with status {status}."),
    };
    message.to_string()
}

fn account_error_object(
    code: String,
    status: i64,
    message: Option<String>,
    contact: Option<String>,
) -> AccountErrorInfo {
    let message = message
        .filter(|message| !message.is_empty())
        .unwrap_or_else(|| account_default_message(&code, status));
    let retryable = account_is_retryable(&code, status);
    let requires_reauthentication = account_requires_reauthentication(&code, status);
    AccountErrorInfo {
        code,
        status,
        message,
        retryable,
        requires_reauthentication,
        contact,
    }
}

/// A locally constructed account error with the documented default message.
pub fn account_local_error(code: &str, message: &str) -> AccountErrorInfo {
    AccountErrorInfo {
        code: code.to_string(),
        status: 0,
        message: message.to_string(),
        retryable: false,
        requires_reauthentication: account_requires_reauthentication(code, 0),
        contact: None,
    }
}

/// Classify a refusal from HTTP status and JSON body.
pub fn account_error_info(status: i64, body: &str) -> AccountErrorInfo {
    let mut reported_code: Option<String> = None;
    let mut reported_message: Option<String> = None;
    let mut reported_contact: Option<String> = None;
    if let Ok(JsonValue::Object(map)) = parse_json(body) {
        if let Some(JsonValue::String(error)) = map.get("error") {
            let message = match map.get("message") {
                None | Some(JsonValue::Null) => Some(None),
                Some(JsonValue::String(message)) => Some(Some(message.clone())),
                Some(_) => None,
            };
            let contact = match map.get("contact") {
                None | Some(JsonValue::Null) => Some(None),
                Some(JsonValue::String(contact)) => Some(Some(contact.clone())),
                Some(_) => None,
            };
            if let (Some(message), Some(contact)) = (message, contact) {
                reported_code = Some(error.clone());
                reported_message = message;
                reported_contact = contact;
            }
        }
    }
    let code = reported_code.unwrap_or_else(|| account_default_code(status).to_string());
    account_error_object(code, status, reported_message, reported_contact)
}

/// Local validation for `appstore/sync` before a request is sent.
pub fn account_app_store_sync_validation(transaction_count: usize) -> Option<AccountErrorInfo> {
    if transaction_count == 0 {
        return Some(account_local_error(
            "INVALID_INPUT",
            "There is no transaction to sync.",
        ));
    }
    if transaction_count > 100 {
        return Some(account_local_error(
            "INVALID_INPUT",
            "At most 100 transactions can be synced at once.",
        ));
    }
    None
}

/// A malformed-response account error with HTTP status 200.
pub fn account_malformed_response_error(message: &str) -> AccountErrorInfo {
    account_error_object(
        "MALFORMED_RESPONSE".to_string(),
        200,
        Some(message.to_string()),
        None,
    )
}

const ACCOUNT_UNREADABLE_SUCCESS_MESSAGE: &str =
    "The account server answered something this app could not read.";

fn malformed_account_response(message: &str) -> AccountErrorInfo {
    account_malformed_response_error(message)
}

/// The generic malformed success-body account error.
pub fn account_unreadable_response_error() -> AccountErrorInfo {
    account_malformed_response_error(ACCOUNT_UNREADABLE_SUCCESS_MESSAGE)
}

/// Validate the `desktops` directory answer's completeness guard.
pub fn account_desktop_directory_validation(result: &JsonValue) -> Option<AccountErrorInfo> {
    let complete = result.get("complete").and_then(JsonValue::as_bool) == Some(true);
    let has_desktops = matches!(result.get("desktops"), Some(JsonValue::Array(_)));
    if complete && has_desktops {
        None
    } else {
        Some(malformed_account_response(
            "The account server did not confirm a complete desktop directory.",
        ))
    }
}

/// Validate the `bootstrap-read` answer's read-only mode and lifetime.
pub fn account_bootstrap_read_validation(result: &JsonValue) -> Option<AccountErrorInfo> {
    let mode_ok = result.get("mode").and_then(JsonValue::as_str) == Some("bootstrap-read");
    let expires = result.get("expiresInMs").and_then(JsonValue::as_i64);
    if mode_ok && expires.is_some_and(|value| value > 0 && value <= 300_000) {
        None
    } else {
        Some(malformed_account_response(
            "The relay did not confirm a short-lived read-only bootstrap credential.",
        ))
    }
}

/// Validate the `{ok}` guard from a device removal answer.
pub fn account_device_removal_validation(result: &JsonValue) -> Option<AccountErrorInfo> {
    match result.get("ok").and_then(JsonValue::as_bool) {
        Some(true) => None,
        Some(false) => Some(malformed_account_response(
            "The account server did not confirm the device removal.",
        )),
        None => Some(malformed_account_response(
            "The account server answered something this app could not read.",
        )),
    }
}

// MARK: - Account request bodies

/// The device descriptor sent with login, register and Apple sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountDevicePayload {
    /// The install id.
    pub id: String,
    /// Device name.
    pub name: String,
    /// Hardware model.
    pub model: String,
    /// Platform wire name.
    pub platform: String,
    /// Marketing version.
    pub app_version: String,
}

impl AccountDevicePayload {
    /// The wire object.
    pub fn to_value(&self) -> JsonValue {
        let mut map = BTreeMap::new();
        map.insert("id".to_string(), json_string(&self.id));
        map.insert("name".to_string(), json_string(&self.name));
        map.insert("model".to_string(), json_string(&self.model));
        map.insert("platform".to_string(), json_string(&self.platform));
        map.insert("appVersion".to_string(), json_string(&self.app_version));
        JsonValue::Object(map)
    }
}

/// The `register/start` or `register` body. A nil code is omitted.
pub fn account_register_body(
    username: &str,
    email: &str,
    password: &str,
    code: Option<&str>,
    device: &AccountDevicePayload,
) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("username".to_string(), json_string(username));
    map.insert("email".to_string(), json_string(email));
    map.insert("password".to_string(), json_string(password));
    if let Some(code) = code {
        map.insert("code".to_string(), json_string(code));
    }
    map.insert("device".to_string(), device.to_value());
    JsonValue::Object(map)
}

/// The `{email}` body.
pub fn account_email_body(email: &str) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("email".to_string(), json_string(email));
    JsonValue::Object(map)
}

/// The `password/reset/complete` body.
pub fn account_reset_complete_body(
    email: &str,
    code: &str,
    password: &str,
    device: &AccountDevicePayload,
) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("email".to_string(), json_string(email));
    map.insert("code".to_string(), json_string(code));
    map.insert("password".to_string(), json_string(password));
    map.insert("device".to_string(), device.to_value());
    JsonValue::Object(map)
}

/// The `login` body. It names an identifier, never a username.
pub fn account_login_body(
    identifier: &str,
    password: &str,
    device: &AccountDevicePayload,
) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("identifier".to_string(), json_string(identifier));
    map.insert("password".to_string(), json_string(password));
    map.insert("device".to_string(), device.to_value());
    JsonValue::Object(map)
}

/// The `apple` body. `fullName` is omitted when nil.
pub fn account_apple_body(
    identity_token: &str,
    nonce: &str,
    device: &AccountDevicePayload,
    full_name: Option<&str>,
) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("identityToken".to_string(), json_string(identity_token));
    map.insert("nonce".to_string(), json_string(nonce));
    map.insert("device".to_string(), device.to_value());
    if let Some(full_name) = full_name {
        map.insert("fullName".to_string(), json_string(full_name));
    }
    JsonValue::Object(map)
}

/// The `connect` body. `engine` is omitted when nil.
pub fn account_connect_body(device_id: &str, engine: Option<&str>) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("deviceId".to_string(), json_string(device_id));
    if let Some(engine) = engine {
        map.insert("engine".to_string(), json_string(engine));
    }
    JsonValue::Object(map)
}

/// The `bootstrap-read` body.
pub fn account_bootstrap_read_body(device_id: &str, engine: &str) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("deviceId".to_string(), json_string(device_id));
    map.insert("engine".to_string(), json_string(engine));
    JsonValue::Object(map)
}

/// The `invite/redeem` body.
pub fn account_redeem_body(code: &str) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("code".to_string(), json_string(code));
    JsonValue::Object(map)
}

/// The `delete` confirmation guard body.
pub fn account_delete_body() -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("confirmation".to_string(), json_string("DELETE"));
    JsonValue::Object(map)
}

/// The `appstore/transaction` body.
pub fn account_app_store_transaction_body(signed_transaction: &str) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert(
        "signedTransaction".to_string(),
        json_string(signed_transaction),
    );
    JsonValue::Object(map)
}

/// The `appstore/sync` body. Callers validate the count first.
pub fn account_app_store_sync_body(transactions: &[String]) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert(
        "signedTransactions".to_string(),
        JsonValue::Array(transactions.iter().map(|item| json_string(item)).collect()),
    );
    JsonValue::Object(map)
}

/// The `surveys/submit` body from already-decoded answers.
pub fn account_survey_submit_body(survey_id: &str, answers: Vec<JsonValue>) -> JsonValue {
    let mut map = BTreeMap::new();
    map.insert("surveyId".to_string(), json_string(survey_id));
    map.insert("answers".to_string(), JsonValue::Array(answers));
    JsonValue::Object(map)
}

// MARK: - Account model computed rules

/// The wire plan, with unknown values decoding as `free`.
pub fn account_plan_wire(raw: Option<&str>) -> &'static str {
    match raw {
        Some("paid") => "paid",
        _ => "free",
    }
}

/// The avatar kind, with unknown values decoding as `generated`.
pub fn account_avatar_kind_wire(raw: Option<&str>) -> &'static str {
    match raw {
        Some("gravatar") => "gravatar",
        _ => "generated",
    }
}

/// Chars to draw in a generated avatar.
pub fn account_display_initials(initials: &str, username: &str) -> String {
    let trimmed = initials.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    username
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().collect::<String>())
        .unwrap_or_default()
}

/// Whether a device-ledger row is a phone or tablet.
pub fn account_device_is_mobile(platform: &str) -> bool {
    platform.eq_ignore_ascii_case("ios")
}

/// Whether a desktop row reports a mobile platform.
pub fn account_desktop_is_mobile(platform: &str) -> bool {
    matches!(
        platform.trim().to_ascii_lowercase().as_str(),
        "ios" | "android" | "ipados"
    )
}

/// Whether a desktop directory row belongs in the desktop roster.
pub fn account_desktop_is_member(platform: &str, device_kind: Option<&str>) -> bool {
    if account_desktop_is_mobile(platform) {
        return false;
    }
    if device_kind
        .map(|kind| kind.trim().eq_ignore_ascii_case("desktop"))
        .unwrap_or(false)
    {
        return true;
    }
    matches!(
        platform.trim().to_ascii_lowercase().as_str(),
        "macos" | "windows" | "linux"
    )
}

/// Whether a sign-in notice is the device-limit warning.
pub fn account_notice_is_device_limit(code: &str) -> bool {
    code == "DEVICE_LIMIT"
}

/// Whether a paid-sources list includes `appstore`.
pub fn account_paid_via_app_store(sources: &[String]) -> bool {
    sources.iter().any(|source| source == "appstore")
}

/// Whether a paid-sources list includes `invite` or `admin`.
pub fn account_paid_via_invite(sources: &[String]) -> bool {
    sources
        .iter()
        .any(|source| source == "invite" || source == "admin")
}

/// Whether an id is a canonical UUID string.
pub fn account_uuid_valid(id: &str) -> bool {
    let bytes = id.as_bytes();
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

// MARK: - Pairing routes

/// One way a pairing attempt can reach the computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingRoute {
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

impl PairingRoute {
    /// How long one attempt over this route may take, in seconds.
    pub fn timeout_seconds(&self) -> u32 {
        match self {
            Self::Direct { .. } => 6,
            Self::Relay { .. } => 20,
        }
    }

    /// The direct `host:port`, when this is a direct route.
    pub fn authority(&self) -> Option<&str> {
        match self {
            Self::Direct { authority } => Some(authority),
            Self::Relay { .. } => None,
        }
    }

    /// The relay base URL, when this is a relay route.
    pub fn base_url(&self) -> Option<&str> {
        match self {
            Self::Direct { .. } => None,
            Self::Relay { base_url } => Some(base_url),
        }
    }

    /// Whether this route goes through the relay.
    pub fn is_relay(&self) -> bool {
        matches!(self, Self::Relay { .. })
    }

    /// The address named in logs.
    pub fn address(&self) -> &str {
        match self {
            Self::Direct { authority } => authority,
            Self::Relay { base_url } => base_url,
        }
    }

    /// Log description, e.g. `direct 10.0.0.5:19390`.
    pub fn description(&self) -> String {
        format!(
            "{} {}",
            if self.is_relay() { "relay" } else { "direct" },
            self.address()
        )
    }

    /// The HTTP URL for one step of pairing over this route.
    pub fn url(&self, path: &str) -> Result<String, MizarError> {
        let url = match self {
            Self::Direct { authority } => http_url(authority, path, false),
            Self::Relay { base_url } => relay_http_url(base_url, path),
        };
        url.ok_or_else(|| self.bad_authority_error())
    }

    /// `BAD_AUTHORITY` error for a route that cannot be dialled.
    pub fn bad_authority_error(&self) -> MizarError {
        MizarError::new(
            "BAD_AUTHORITY",
            format!("\"{}\" is not an address this app can dial", self.address()),
            false,
        )
    }

    /// The pairing request URL over this route.
    pub fn pair_url(&self) -> Result<String, MizarError> {
        self.url(&format!("{HTTP_PREFIX}/pair"))
    }
}

/// Ordered pairing routes for a decoded target. Direct first, then relay.
pub fn pairing_routes_plan(authority: Option<&str>, base_url: Option<&str>) -> Vec<PairingRoute> {
    let mut routes = Vec::new();
    if let Some(authority) = authority.filter(|value| !value.is_empty()) {
        routes.push(PairingRoute::Direct {
            authority: authority.to_string(),
        });
    }
    if let Some(base_url) = base_url
        .filter(|value| !value.is_empty())
        .filter(|value| is_usable_base_url(value))
    {
        routes.push(PairingRoute::Relay {
            base_url: base_url.to_string(),
        });
    }
    routes
}

/// The `BAD_AUTHORITY` error when a target carries no dialable address.
pub fn pairing_plan_empty_error() -> MizarError {
    MizarError::new(
        "BAD_AUTHORITY",
        "the scan carries no address this app can dial",
        false,
    )
}

/// The single-route selection used by the direct `pair(authority:...)` entry.
pub fn pairing_single_route(
    authority: Option<&str>,
    base_url: Option<&str>,
) -> Result<PairingRoute, MizarError> {
    if let Some(authority) = authority.filter(|value| !value.is_empty()) {
        return Ok(PairingRoute::Direct {
            authority: authority.to_string(),
        });
    }
    if let Some(base_url) = base_url.filter(|value| !value.is_empty()) {
        return Ok(PairingRoute::Relay {
            base_url: base_url.to_string(),
        });
    }
    Err(pairing_single_route_error(authority, base_url))
}

/// The `BAD_AUTHORITY` error for the single-route selector.
pub fn pairing_single_route_error(authority: Option<&str>, base_url: Option<&str>) -> MizarError {
    let address = authority.or(base_url).unwrap_or("");
    MizarError::new(
        "BAD_AUTHORITY",
        format!("\"{address}\" is not an address this app can dial"),
        false,
    )
}

/// Only a route where nothing answered falls through to the next route.
pub fn pairing_should_fall_through(host_answered: bool) -> bool {
    !host_answered
}

/// The fallback error when no route answered at all.
pub fn pairing_unreachable_error() -> MizarError {
    MizarError::new("UNREACHABLE", "no route reached the host", false)
}

/// Human description for a pairing HTTP status.
pub fn pairing_describe_status(status: i64) -> String {
    match status {
        401 => "The host refused the request.".to_string(),
        403 => "The host refused the request because it did not come from a trusted address."
            .to_string(),
        404 => "Nothing is listening at that address.".to_string(),
        405 => "The host does not accept that request.".to_string(),
        410 => "That pairing code is no longer valid. Generate a new one on the host.".to_string(),
        413 => "The request was too large.".to_string(),
        429 => "Too many attempts. Wait a moment and try again.".to_string(),
        _ => format!("The host answered with status {status}."),
    }
}

/// Map a pairing refusal status and body to an actionable error.
pub fn pairing_failure(status: i64, body: &str) -> MizarError {
    let reported = parse_json(body).ok().and_then(|value| match value {
        JsonValue::Object(map) => {
            let mut error: Option<String> = None;
            for (key, item) in &map {
                let JsonValue::String(text) = item else {
                    return None;
                };
                if key == "error" {
                    error = Some(text.clone());
                }
            }
            error
        }
        _ => None,
    });
    let code = reported.unwrap_or_else(|| "PAIRING_FAILED".to_string());
    let message = match code.as_str() {
        "PAIRING_CODE_INVALID" => {
            "That pairing code is not right. Check the code shown on the host.".to_string()
        }
        "PAIRING_CODE_EXPIRED" => {
            "That pairing code has expired. Generate a new one on the host.".to_string()
        }
        "PAIRING_CODE_UNKNOWN" => {
            "That pairing code is no longer valid. Generate a new one on the host.".to_string()
        }
        "RATE_LIMITED" => "Too many attempts. Wait a moment and try again.".to_string(),
        "MALFORMED_FRAME" => {
            "The host could not read the request. Check that the app is up to date.".to_string()
        }
        _ => pairing_describe_status(status),
    };
    MizarError::new(
        code.clone(),
        message,
        code == "RATE_LIMITED" || status >= 500,
    )
}

/// Map a non-200 `/hello` response to the error `PairingClient.hello` throws.
pub fn pairing_hello_failure(status: i64) -> MizarError {
    MizarError::new(
        "HELLO_FAILED",
        pairing_describe_status(status),
        status >= 500,
    )
}

// MARK: - Attachment upload

/// Default chunk size documented by the protocol.
pub const UPLOAD_CHUNK_BYTES: usize = 131_072;

/// What kind of attachment this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    /// A photo, normalised before upload.
    Image,
    /// Any file.
    File,
}

impl AttachmentKind {
    /// Wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::File => "file",
        }
    }

    /// Parse the wire spelling.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "image" => Some(Self::Image),
            "file" => Some(Self::File),
            _ => None,
        }
    }
}

/// The host's record of a finished attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRef {
    /// Host attachment id.
    pub attachment_id: String,
    /// Image or file.
    pub kind: AttachmentKind,
    /// Stored file name.
    pub name: String,
    /// Media type.
    pub media_type: String,
    /// Stored byte size.
    pub byte_size: i64,
}

/// One protocol call the shell must perform.
#[derive(Debug, Clone, PartialEq)]
pub struct UploadCall {
    /// Wire method name.
    pub method: &'static str,
    /// Payload object.
    pub payload: JsonValue,
}

impl UploadCall {
    /// Payload as JSON text.
    pub fn payload_json(&self) -> String {
        self.payload.to_json()
    }
}

/// One step produced by the upload state machine.
#[derive(Debug, Clone, PartialEq)]
pub struct UploadStep {
    /// The next call to perform, when there is one.
    pub call: Option<UploadCall>,
    /// Progress fractions to report (usually one chunk boundary).
    pub progress: Vec<f64>,
    /// Present once `upload.finish` succeeds.
    pub attachment: Option<AttachmentRef>,
    /// Present once the upload is terminally failed.
    pub error: Option<MizarError>,
}

#[derive(Debug, Clone)]
enum UploadPhase {
    Begin,
    Chunk {
        upload_id: String,
        chunk_bytes: usize,
        offset: usize,
        index: i64,
    },
    Finish {
        upload_id: String,
    },
    Abort {
        upload_id: String,
        error: MizarError,
    },
    Finished(AttachmentRef),
    Failed(MizarError),
}

/// Pure chunked-upload sequencer.
#[derive(Debug, Clone)]
pub struct UploadSequencer {
    session_id: String,
    kind: AttachmentKind,
    name: String,
    media_type: String,
    data: Vec<u8>,
    phase: UploadPhase,
}

impl UploadSequencer {
    /// Create a sequencer awaiting its `upload.begin` call.
    pub fn new(
        session_id: impl Into<String>,
        kind: AttachmentKind,
        name: impl Into<String>,
        media_type: impl Into<String>,
        data: Vec<u8>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            kind,
            name: name.into(),
            media_type: media_type.into(),
            data,
            phase: UploadPhase::Begin,
        }
    }

    /// The call currently awaiting an answer, when any.
    pub fn pending_call(&self) -> Option<UploadCall> {
        match &self.phase {
            UploadPhase::Begin => {
                let mut payload = BTreeMap::new();
                payload.insert("sessionId".to_string(), json_string(&self.session_id));
                payload.insert("kind".to_string(), json_string(self.kind.as_str()));
                payload.insert("name".to_string(), json_string(&self.name));
                payload.insert("mediaType".to_string(), json_string(&self.media_type));
                payload.insert(
                    "byteSize".to_string(),
                    JsonValue::Integer(self.data.len() as i64),
                );
                Some(UploadCall {
                    method: "upload.begin",
                    payload: JsonValue::Object(payload),
                })
            }
            UploadPhase::Chunk {
                upload_id,
                chunk_bytes,
                offset,
                index,
            } => {
                let end = (*offset + *chunk_bytes).min(self.data.len());
                let piece = base64_encode(&self.data[*offset..end]);
                let mut payload = BTreeMap::new();
                payload.insert("uploadId".to_string(), json_string(upload_id));
                payload.insert("index".to_string(), JsonValue::Integer(*index));
                payload.insert("data".to_string(), json_string(&piece));
                Some(UploadCall {
                    method: "upload.chunk",
                    payload: JsonValue::Object(payload),
                })
            }
            UploadPhase::Finish { upload_id } => Some(UploadCall {
                method: "upload.finish",
                payload: upload_id_payload(upload_id),
            }),
            UploadPhase::Abort { upload_id, .. } => Some(UploadCall {
                method: "upload.abort",
                payload: upload_id_payload(upload_id),
            }),
            UploadPhase::Finished(_) | UploadPhase::Failed(_) => None,
        }
    }

    /// The wire method currently awaiting an answer.
    pub fn pending_method(&self) -> Option<&'static str> {
        self.pending_call().map(|call| call.method)
    }

    /// Whether the upload has finished or failed.
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.phase,
            UploadPhase::Finished(_) | UploadPhase::Failed(_)
        )
    }

    /// Whether the upload produced its attachment record.
    pub fn is_finished(&self) -> bool {
        matches!(self.phase, UploadPhase::Finished(_))
    }

    /// Whether the upload terminally failed.
    pub fn is_failed(&self) -> bool {
        matches!(self.phase, UploadPhase::Failed(_))
    }

    /// Feed the result of the pending call. `None` and JSON `null` are both
    /// "no result"; other text is parsed as one JSON value.
    pub fn handle_result(&mut self, result_json: Option<&str>) -> UploadStep {
        let parsed = result_json.and_then(|text| parse_json(text).ok());
        let value = parsed
            .as_ref()
            .filter(|value| !matches!(value, JsonValue::Null));
        match &self.phase {
            UploadPhase::Begin => self.handle_begin(value),
            UploadPhase::Chunk {
                upload_id,
                chunk_bytes,
                offset,
                index,
            } => {
                let upload_id = upload_id.clone();
                let chunk_bytes = *chunk_bytes;
                let offset = *offset;
                let index = *index;
                self.handle_chunk(value, &upload_id, chunk_bytes, offset, index)
            }
            UploadPhase::Finish { upload_id } => {
                let upload_id = upload_id.clone();
                self.handle_finish(value, &upload_id)
            }
            UploadPhase::Abort { error, .. } => {
                let error = error.clone();
                self.phase = UploadPhase::Failed(error.clone());
                UploadStep {
                    call: None,
                    progress: Vec::new(),
                    attachment: None,
                    error: Some(error),
                }
            }
            UploadPhase::Finished(attachment) => UploadStep {
                call: None,
                progress: Vec::new(),
                attachment: Some(attachment.clone()),
                error: None,
            },
            UploadPhase::Failed(error) => UploadStep {
                call: None,
                progress: Vec::new(),
                attachment: None,
                error: Some(error.clone()),
            },
        }
    }

    /// Feed a host or transport failure for the pending call.
    pub fn handle_failure(&mut self, error: MizarError) -> UploadStep {
        match &self.phase {
            UploadPhase::Begin => {
                self.phase = UploadPhase::Failed(error.clone());
                UploadStep {
                    call: None,
                    progress: Vec::new(),
                    attachment: None,
                    error: Some(error),
                }
            }
            UploadPhase::Chunk { upload_id, .. } | UploadPhase::Finish { upload_id } => {
                let upload_id = upload_id.clone();
                self.phase = UploadPhase::Abort {
                    upload_id: upload_id.clone(),
                    error,
                };
                UploadStep {
                    call: self.pending_call(),
                    progress: Vec::new(),
                    attachment: None,
                    error: None,
                }
            }
            UploadPhase::Abort { error, .. } => {
                let error = error.clone();
                self.phase = UploadPhase::Failed(error.clone());
                UploadStep {
                    call: None,
                    progress: Vec::new(),
                    attachment: None,
                    error: Some(error),
                }
            }
            UploadPhase::Finished(attachment) => UploadStep {
                call: None,
                progress: Vec::new(),
                attachment: Some(attachment.clone()),
                error: None,
            },
            UploadPhase::Failed(error) => UploadStep {
                call: None,
                progress: Vec::new(),
                attachment: None,
                error: Some(error.clone()),
            },
        }
    }

    fn handle_begin(&mut self, value: Option<&JsonValue>) -> UploadStep {
        let Some(value) = value else {
            let error =
                MizarError::new("UPLOAD_FAILED", "the host did not start the upload", false);
            self.phase = UploadPhase::Failed(error.clone());
            return UploadStep {
                call: None,
                progress: Vec::new(),
                attachment: None,
                error: Some(error),
            };
        };
        let Some(upload_id) = value.get("uploadId").and_then(JsonValue::as_str) else {
            return self.fail_begin_malformed();
        };
        let server_chunk_bytes = match value.get("chunkBytes") {
            None | Some(JsonValue::Null) => Some(0),
            Some(item) => item.as_i64(),
        };
        let Some(server_chunk_bytes) = server_chunk_bytes else {
            return self.fail_begin_malformed();
        };
        let chunk_bytes = if server_chunk_bytes > 0 {
            usize::try_from(server_chunk_bytes).unwrap_or(UPLOAD_CHUNK_BYTES)
        } else {
            UPLOAD_CHUNK_BYTES
        };
        if self.data.is_empty() {
            self.phase = UploadPhase::Finish {
                upload_id: upload_id.to_string(),
            };
        } else {
            self.phase = UploadPhase::Chunk {
                upload_id: upload_id.to_string(),
                chunk_bytes,
                offset: 0,
                index: 0,
            };
        }
        UploadStep {
            call: self.pending_call(),
            progress: Vec::new(),
            attachment: None,
            error: None,
        }
    }

    fn fail_begin_malformed(&mut self) -> UploadStep {
        let error = MizarError::new(
            "MALFORMED_RESPONSE",
            "the host's upload start was not readable",
            false,
        );
        self.phase = UploadPhase::Failed(error.clone());
        UploadStep {
            call: None,
            progress: Vec::new(),
            attachment: None,
            error: Some(error),
        }
    }

    fn handle_chunk(
        &mut self,
        value: Option<&JsonValue>,
        upload_id: &str,
        chunk_bytes: usize,
        offset: usize,
        index: i64,
    ) -> UploadStep {
        let received = value
            .and_then(|item| item.get("received"))
            .and_then(JsonValue::as_i64);
        if let Some(received) = received {
            if received != index + 1 {
                let error = MizarError::new(
                    "UPLOAD_BAD_CHUNK",
                    format!("the host acknowledged chunk {received} after chunk {index}"),
                    false,
                );
                self.phase = UploadPhase::Abort {
                    upload_id: upload_id.to_string(),
                    error,
                };
                return UploadStep {
                    call: self.pending_call(),
                    progress: Vec::new(),
                    attachment: None,
                    error: None,
                };
            }
        }
        let end = (offset + chunk_bytes).min(self.data.len());
        let progress = end as f64 / self.data.len() as f64;
        let next_index = index + 1;
        if end >= self.data.len() {
            self.phase = UploadPhase::Finish {
                upload_id: upload_id.to_string(),
            };
        } else {
            self.phase = UploadPhase::Chunk {
                upload_id: upload_id.to_string(),
                chunk_bytes,
                offset: end,
                index: next_index,
            };
        }
        UploadStep {
            call: self.pending_call(),
            progress: vec![progress],
            attachment: None,
            error: None,
        }
    }

    fn handle_finish(&mut self, value: Option<&JsonValue>, upload_id: &str) -> UploadStep {
        let Some(value) = value else {
            return self.fail_finish(upload_id, "the host did not report the finished attachment");
        };
        let Some(attachment) = decode_attachment_ref(value) else {
            return self.fail_finish(upload_id, "the host's attachment record was not readable");
        };
        self.phase = UploadPhase::Finished(attachment.clone());
        UploadStep {
            call: None,
            progress: vec![1.0],
            attachment: Some(attachment),
            error: None,
        }
    }

    fn fail_finish(&mut self, upload_id: &str, message: &str) -> UploadStep {
        let error = MizarError::new("UPLOAD_INCOMPLETE", message, false);
        self.phase = UploadPhase::Abort {
            upload_id: upload_id.to_string(),
            error,
        };
        UploadStep {
            call: self.pending_call(),
            progress: Vec::new(),
            attachment: None,
            error: None,
        }
    }
}

fn upload_id_payload(upload_id: &str) -> JsonValue {
    let mut payload = BTreeMap::new();
    payload.insert("uploadId".to_string(), json_string(upload_id));
    JsonValue::Object(payload)
}

fn decode_attachment_ref(value: &JsonValue) -> Option<AttachmentRef> {
    let attachment_id = value.get("attachmentId")?.as_str()?.to_string();
    let kind = AttachmentKind::parse(value.get("kind")?.as_str()?)?;
    let name = value.get("name")?.as_str()?.to_string();
    let media_type = value.get("mediaType")?.as_str()?.to_string();
    let byte_size = value.get("byteSize")?.as_i64()?;
    Some(AttachmentRef {
        attachment_id,
        kind,
        name,
        media_type,
        byte_size,
    })
}

/// Standard base64 with padding, matching Swift `base64EncodedString()`.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(first >> 2) as usize] as char);
        out.push(TABLE[(((first & 0x03) << 4) | (second >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(third & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> AccountDevicePayload {
        AccountDevicePayload {
            id: "install-1".to_string(),
            name: "iPhone".to_string(),
            model: "iPhone18,1".to_string(),
            platform: "ios".to_string(),
            app_version: "0.9.2".to_string(),
        }
    }

    fn decode_base64(text: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let bytes = text.as_bytes();
        let value = |byte: u8| -> u8 {
            match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => 0,
            }
        };
        let mut index = 0;
        while index < bytes.len() {
            let first = value(bytes[index]);
            let second = value(bytes[index + 1]);
            out.push((first << 2) | (second >> 4));
            if bytes[index + 2] != b'=' {
                let third = value(bytes[index + 2]);
                out.push((second << 4) | (third >> 2));
                if bytes[index + 3] != b'=' {
                    let fourth = value(bytes[index + 3]);
                    out.push((third << 6) | fourth);
                }
            }
            index += 4;
        }
        out
    }

    // MARK: - Account URL rules

    #[test]
    fn account_host_and_developer_relay_override() {
        assert!(account_is_host(
            "https://dshmizar-1.shirazu-nagisa.com/account/v1",
            None
        ));
        assert!(account_is_host(
            "https://dshmizar-1.shirazu-nagisa.com:8443/r/ROOM",
            None
        ));
        assert!(account_is_host(
            "https://DSHMizar-1.shirazu-nagisa.com",
            None
        ));
        assert!(!account_is_host("https://evil.example", None));
        assert!(!account_is_host("not a url", None));
        assert!(account_is_host(
            "https://dshmizar-1.shirazu-nagisa.com/lab/r/ROOM",
            Some("https://dshmizar-1.shirazu-nagisa.com/lab/")
        ));
        assert!(!account_is_host(
            "https://evil.example/lab/r/ROOM",
            Some("https://dshmizar-1.shirazu-nagisa.com/lab")
        ));
        assert_eq!(
            developer_relay_normalized(Some(" https://dshmizar-1.shirazu-nagisa.com/lab/?a=1#f ")),
            Some(DEVELOPER_RELAY_DEFAULT_BASE_URL.to_string())
        );
        assert_eq!(
            developer_relay_normalized(Some("https://user:pass@dshmizar-1.shirazu-nagisa.com/lab")),
            None
        );
        assert_eq!(developer_relay_normalized(Some("   ")), None);
    }

    #[test]
    fn only_trusted_lab_desktop_routes_rewrite_production_base() {
        let production = ACCOUNT_PRODUCTION_BASE_URL;
        let lab = "https://dshmizar-1.shirazu-nagisa.com/lab/account/v1";
        for path in ["desktops", "connect", "bootstrap-read"] {
            assert_eq!(
                account_request_base_url(production, path, Some(DEVELOPER_RELAY_DEFAULT_BASE_URL)),
                lab
            );
        }
        assert_eq!(
            account_request_base_url(production, "me", Some(DEVELOPER_RELAY_DEFAULT_BASE_URL)),
            production
        );
        let custom = "https://relay.example/account/v1";
        assert_eq!(
            account_request_base_url(custom, "desktops", Some(DEVELOPER_RELAY_DEFAULT_BASE_URL)),
            custom
        );
        for untrusted in [
            "https://evil.example/lab",
            "https://dshmizar-1.shirazu-nagisa.com/lab2",
            "http://dshmizar-1.shirazu-nagisa.com/lab",
        ] {
            assert_eq!(
                account_request_base_url(production, "connect", Some(untrusted)),
                production
            );
        }
        assert_eq!(
            account_request_url(
                production,
                "desktops",
                Some(DEVELOPER_RELAY_DEFAULT_BASE_URL)
            ),
            "https://dshmizar-1.shirazu-nagisa.com/lab/account/v1/desktops"
        );
        assert_eq!(
            account_request_url(production, "me", Some(DEVELOPER_RELAY_DEFAULT_BASE_URL)),
            "https://dshmizar-1.shirazu-nagisa.com/account/v1/me"
        );
        assert_eq!(
            account_request_url(custom, "invite/redeem", None),
            "https://relay.example/account/v1/invite/redeem"
        );
        assert_eq!(
            append_path_component("https://relay.example/", "me"),
            "https://relay.example/me"
        );
    }

    // MARK: - Account requests

    #[test]
    fn account_request_bodies_match_the_contract() {
        let register = account_register_body(
            "shirazu",
            "A@B.com",
            "correct horse",
            Some("123456"),
            &device(),
        );
        assert_eq!(
            register.get("username").and_then(JsonValue::as_str),
            Some("shirazu")
        );
        assert_eq!(
            register.get("email").and_then(JsonValue::as_str),
            Some("A@B.com")
        );
        assert_eq!(
            register.get("password").and_then(JsonValue::as_str),
            Some("correct horse")
        );
        assert_eq!(
            register.get("code").and_then(JsonValue::as_str),
            Some("123456")
        );
        let sent_device = register.get("device").expect("device");
        assert_eq!(
            sent_device.get("id").and_then(JsonValue::as_str),
            Some("install-1")
        );
        assert_eq!(
            sent_device.get("platform").and_then(JsonValue::as_str),
            Some("ios")
        );
        assert_eq!(
            sent_device.get("appVersion").and_then(JsonValue::as_str),
            Some("0.9.2")
        );
        let start = account_register_body("shirazu", "A@B.com", "correct horse", None, &device());
        assert!(start.get("code").is_none());

        let login = account_login_body("a@b.com", "pw", &device());
        assert_eq!(
            login.get("identifier").and_then(JsonValue::as_str),
            Some("a@b.com")
        );
        assert!(login.get("username").is_none());

        let apple = account_apple_body(
            "header.payload.sig",
            "raw-nonce",
            &device(),
            Some("Shirazu Nagisa"),
        );
        assert_eq!(
            apple.get("identityToken").and_then(JsonValue::as_str),
            Some("header.payload.sig")
        );
        assert_eq!(
            apple.get("nonce").and_then(JsonValue::as_str),
            Some("raw-nonce")
        );
        assert_eq!(
            apple.get("fullName").and_then(JsonValue::as_str),
            Some("Shirazu Nagisa")
        );
        assert!(account_apple_body("t", "n", &device(), None)
            .get("fullName")
            .is_none());

        assert_eq!(
            account_redeem_body("ABC-123")
                .get("code")
                .and_then(JsonValue::as_str),
            Some("ABC-123")
        );
        assert_eq!(
            account_app_store_transaction_body("jws.here")
                .get("signedTransaction")
                .and_then(JsonValue::as_str),
            Some("jws.here")
        );
        let sync = account_app_store_sync_body(&["a".to_string(), "b".to_string()]);
        let JsonValue::Array(items) = sync.get("signedTransactions").expect("list") else {
            panic!("expected array");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].as_str(), Some("a"));
        assert_eq!(items[1].as_str(), Some("b"));
        assert_eq!(
            account_delete_body()
                .get("confirmation")
                .and_then(JsonValue::as_str),
            Some("DELETE")
        );
        assert_eq!(
            account_email_body("a@b.com")
                .get("email")
                .and_then(JsonValue::as_str),
            Some("a@b.com")
        );
        let reset = account_reset_complete_body("a@b.com", "123456", "new pw", &device());
        assert_eq!(
            reset.get("code").and_then(JsonValue::as_str),
            Some("123456")
        );
        assert!(reset.get("device").is_some());

        let connect = account_connect_body("d1", None);
        assert_eq!(
            connect.get("deviceId").and_then(JsonValue::as_str),
            Some("d1")
        );
        assert!(connect.get("engine").is_none());
        let connect_engine = account_connect_body("d1", Some("opencode"));
        assert_eq!(
            connect_engine.get("engine").and_then(JsonValue::as_str),
            Some("opencode")
        );

        let bootstrap = account_bootstrap_read_body("desktop-1", "dsh");
        assert_eq!(
            bootstrap.get("deviceId").and_then(JsonValue::as_str),
            Some("desktop-1")
        );
        assert_eq!(
            bootstrap.get("engine").and_then(JsonValue::as_str),
            Some("dsh")
        );
        assert!(bootstrap.get("mode").is_none());

        let survey = account_survey_submit_body("s1", vec![json_string("yes")]);
        assert_eq!(
            survey.get("surveyId").and_then(JsonValue::as_str),
            Some("s1")
        );
        assert_eq!(
            survey
                .get("answers")
                .and_then(|answers| answers.get_index(0))
                .and_then(JsonValue::as_str),
            Some("yes")
        );
    }

    #[test]
    fn app_store_sync_local_validation_sends_nothing() {
        let empty = account_app_store_sync_validation(0).expect("empty error");
        assert_eq!(empty.code, "INVALID_INPUT");
        assert_eq!(empty.message, "There is no transaction to sync.");
        assert!(!empty.retryable);
        let too_many = account_app_store_sync_validation(101).expect("too many");
        assert_eq!(too_many.code, "INVALID_INPUT");
        assert_eq!(
            too_many.message,
            "At most 100 transactions can be synced at once."
        );
        assert!(account_app_store_sync_validation(1).is_none());
        assert!(account_app_store_sync_validation(100).is_none());
    }

    // MARK: - Account errors

    #[test]
    fn account_error_classification_matches_swift_tests() {
        let revoked = account_error_info(
            401,
            r#"{"error":"SESSION_REVOKED","message":"This device was signed out."}"#,
        );
        assert_eq!(revoked.code, "SESSION_REVOKED");
        assert_eq!(revoked.status, 401);
        assert!(revoked.requires_reauthentication);
        assert_eq!(revoked.message, "This device was signed out.");
        assert!(!revoked.retryable);
        assert!(!revoked.is_transient());

        let invite = account_error_info(
            410,
            r#"{"error":"INVITE_EXPIRED","message":"That invite code has expired."}"#,
        );
        assert_eq!(invite.code, "INVITE_EXPIRED");
        assert!(!invite.retryable);

        let self_device = account_error_info(
            403,
            r#"{"error":"SELF_DEVICE","message":"You cannot remove this device."}"#,
        );
        assert_eq!(self_device.code, "SELF_DEVICE");
        assert_eq!(self_device.status, 403);
        assert_eq!(self_device.message, "You cannot remove this device.");
        assert!(!self_device.requires_reauthentication);

        let gone = account_error_info(
            404,
            r#"{"error":"NO_SUCH_DEVICE","message":"That device is not on this account."}"#,
        );
        assert_eq!(gone.code, "NO_SUCH_DEVICE");
        assert_eq!(gone.status, 404);
        assert!(!gone.retryable);

        let limited = account_error_info(429, "");
        assert_eq!(limited.code, "RATE_LIMITED");
        assert!(limited.retryable);
        assert!(!limited.message.is_empty());

        let fault = account_error_info(503, "not json");
        assert_eq!(fault.code, "INTERNAL");
        assert!(fault.retryable);
        assert_eq!(
            fault.message,
            "The account server had a problem. Try again shortly."
        );

        let disabled = account_error_info(
            403,
            r#"{"error":"ACCOUNT_DISABLED","message":"","contact":"appeal@example.com"}"#,
        );
        assert_eq!(disabled.message, "This account has been disabled.");
        assert_eq!(disabled.contact.as_deref(), Some("appeal@example.com"));
        assert!(disabled.requires_reauthentication);

        let unknown = account_error_info(418, r#"{"error":"NEW_CODE"}"#);
        assert_eq!(unknown.code, "NEW_CODE");
        assert_eq!(
            unknown.message,
            "The account server answered with status 418."
        );
        assert!(!unknown.retryable);

        let malformed_body = account_error_info(400, r#"{"error":"X","message":5}"#);
        assert_eq!(malformed_body.code, "INVALID_INPUT");
        assert_eq!(
            malformed_body.message,
            "The account server could not accept those details."
        );
    }

    #[test]
    fn account_status_and_transport_rules() {
        assert!(account_status_is_success(200));
        assert!(account_status_is_success(299));
        assert!(!account_status_is_success(204));
        assert!(!account_status_is_success(302));
        assert!(!account_status_is_success(500));

        let offline =
            account_transport_error("The Internet connection appears to be offline.", false);
        assert_eq!(offline.code, "NETWORK");
        assert_eq!(offline.status, 0);
        assert!(offline.retryable);
        let cancelled = account_transport_error("cancelled", true);
        assert_eq!(cancelled.code, "NETWORK");
        assert!(!cancelled.retryable);
        let cancel = account_cancelled_transport_error();
        assert_eq!(cancel.message, "The request was cancelled.");
        assert!(!cancel.retryable);

        assert!(account_requires_reauthentication("X", 401));
        assert!(account_requires_reauthentication("SESSION_REVOKED", 403));
        assert!(account_requires_reauthentication("ACCOUNT_DISABLED", 403));
        assert!(!account_requires_reauthentication("USERNAME_TAKEN", 409));
        assert!(!account_requires_reauthentication("NETWORK", 0));
    }

    #[test]
    fn account_answer_validation_guards() {
        for body in [
            r#"{"desktops":[]}"#,
            r#"{"complete":false,"desktops":[]}"#,
            r#"{"complete":true}"#,
        ] {
            let value = parse_json(body).expect("json");
            let error = account_desktop_directory_validation(&value).expect("malformed");
            assert_eq!(error.code, "MALFORMED_RESPONSE");
            assert!(!error.retryable);
        }
        let complete = parse_json(r#"{"complete":true,"desktops":[]}"#).expect("json");
        assert!(account_desktop_directory_validation(&complete).is_none());

        let legacy =
            parse_json(r#"{"room":"ROOM-WRITE","token":"ordinary-write-token"}"#).expect("json");
        let error = account_bootstrap_read_validation(&legacy).expect("legacy rejected");
        assert_eq!(error.code, "MALFORMED_RESPONSE");
        assert_eq!(
            error.message,
            "The relay did not confirm a short-lived read-only bootstrap credential."
        );
        let valid = parse_json(
            r#"{"room":"ROOM-READ","token":"mz_readonly","mode":"bootstrap-read","expiresInMs":120000}"#,
        )
        .expect("json");
        assert!(account_bootstrap_read_validation(&valid).is_none());
        for ms in [0, 300_001] {
            let invalid = parse_json(&format!(
                r#"{{"room":"R","token":"t","mode":"bootstrap-read","expiresInMs":{ms}}}"#
            ))
            .expect("json");
            assert!(account_bootstrap_read_validation(&invalid).is_some());
        }

        let unconfirmed = parse_json(r#"{"ok":false}"#).expect("json");
        let error = account_device_removal_validation(&unconfirmed).expect("unconfirmed");
        assert_eq!(error.code, "MALFORMED_RESPONSE");
        assert!(!error.retryable);
        let confirmed = parse_json(r#"{"ok":true,"deviceId":"install-2"}"#).expect("json");
        assert!(account_device_removal_validation(&confirmed).is_none());
    }

    // MARK: - Account model rules

    #[test]
    fn account_model_computed_rules() {
        assert_eq!(account_plan_wire(Some("paid")), "paid");
        assert_eq!(account_plan_wire(Some("platinum")), "free");
        assert_eq!(account_plan_wire(None), "free");
        assert_eq!(account_avatar_kind_wire(Some("gravatar")), "gravatar");
        assert_eq!(account_avatar_kind_wire(Some("weird")), "generated");
        assert_eq!(account_display_initials(" S ", "shirazu"), "S");
        assert_eq!(account_display_initials("", "minimal"), "M");
        assert_eq!(account_display_initials("  \n", "shirazu"), "S");

        assert!(account_device_is_mobile("ios"));
        assert!(account_device_is_mobile("IOS"));
        assert!(!account_device_is_mobile("macos"));
        assert!(!account_device_is_mobile("windows"));

        assert!(account_desktop_is_member("macos", None));
        assert!(account_desktop_is_member("macos", Some("desktop")));
        assert!(account_desktop_is_member("linux", None));
        assert!(account_desktop_is_member("windows", Some("desktop")));
        assert!(!account_desktop_is_member("ios", Some("desktop")));
        assert!(!account_desktop_is_member("android", Some("desktop")));
        assert!(!account_desktop_is_member("ipados", Some("desktop")));
        assert!(!account_desktop_is_member("freebsd", None));
        assert!(account_desktop_is_member("freebsd", Some("desktop")));
        assert!(account_desktop_is_mobile(" IOS "));

        assert!(account_notice_is_device_limit("DEVICE_LIMIT"));
        assert!(!account_notice_is_device_limit("OTHER"));
        let sources = vec!["invite".to_string(), "appstore".to_string()];
        assert!(account_paid_via_invite(&sources));
        assert!(account_paid_via_app_store(&sources));
        assert!(!account_paid_via_app_store(&["admin".to_string()]));
        assert!(account_paid_via_invite(&["admin".to_string()]));
        assert!(account_uuid_valid("3f2b8c1e-9a4d-4f6e-8b1a-2c3d4e5f6a7b"));
        assert!(!account_uuid_valid("not-a-uuid"));
    }

    // MARK: - Pairing

    #[test]
    fn pairing_route_plan_orders_direct_then_relay() {
        let direct = "10.0.0.5:19390";
        let relay = "https://relay.example.com/r/ABCD";
        assert_eq!(
            pairing_routes_plan(Some(direct), Some(relay)),
            vec![
                PairingRoute::Direct {
                    authority: direct.to_string()
                },
                PairingRoute::Relay {
                    base_url: relay.to_string()
                }
            ]
        );
        assert_eq!(
            pairing_routes_plan(Some(direct), None),
            vec![PairingRoute::Direct {
                authority: direct.to_string()
            }]
        );
        assert_eq!(
            pairing_routes_plan(None, Some(relay)),
            vec![PairingRoute::Relay {
                base_url: relay.to_string()
            }]
        );
        assert!(pairing_routes_plan(None, None).is_empty());
        assert_eq!(
            pairing_routes_plan(Some(direct), Some("ftp://relay.example.com/r/ABCD")),
            vec![PairingRoute::Direct {
                authority: direct.to_string()
            }]
        );
        assert_eq!(
            pairing_routes_plan(None, Some("https://relay.example.com/r/ABCD"))
                .first()
                .map(PairingRoute::timeout_seconds),
            Some(20)
        );
    }

    #[test]
    fn pairing_route_timeouts_descriptions_and_urls() {
        let direct = PairingRoute::Direct {
            authority: "10.0.0.5:19390".to_string(),
        };
        let relay = PairingRoute::Relay {
            base_url: "https://relay.example.com/r/ABCD".to_string(),
        };
        assert_eq!(direct.timeout_seconds(), 6);
        assert_eq!(relay.timeout_seconds(), 20);
        assert!(!direct.is_relay());
        assert!(relay.is_relay());
        assert_eq!(direct.authority(), Some("10.0.0.5:19390"));
        assert_eq!(direct.base_url(), None);
        assert_eq!(relay.base_url(), Some("https://relay.example.com/r/ABCD"));
        assert_eq!(direct.address(), "10.0.0.5:19390");
        assert_eq!(direct.description(), "direct 10.0.0.5:19390");
        assert_eq!(
            relay.description(),
            "relay https://relay.example.com/r/ABCD"
        );
        assert_eq!(
            direct.pair_url().as_deref(),
            Ok("http://10.0.0.5:19390/mizar/v1/pair")
        );
        assert_eq!(
            relay.pair_url().as_deref(),
            Ok("https://relay.example.com/r/ABCD/mizar/v1/pair")
        );

        let bad = PairingRoute::Direct {
            authority: "not a host".to_string(),
        };
        let error = bad.url("/mizar/v1/pair").expect_err("undialable");
        assert_eq!(error.code, "BAD_AUTHORITY");
        assert_eq!(
            error.message,
            "\"not a host\" is not an address this app can dial"
        );
    }

    #[test]
    fn pairing_fallback_rule_and_errors() {
        assert!(pairing_should_fall_through(false));
        assert!(!pairing_should_fall_through(true));

        let invalid = pairing_failure(401, r#"{"error":"PAIRING_CODE_INVALID"}"#);
        assert_eq!(invalid.code, "PAIRING_CODE_INVALID");
        assert!(invalid.message.contains("not right"));
        assert!(!invalid.retryable);

        let expired = pairing_failure(410, r#"{"error":"PAIRING_CODE_EXPIRED"}"#);
        assert_eq!(expired.code, "PAIRING_CODE_EXPIRED");
        assert!(expired.message.contains("expired"));

        let unknown = pairing_failure(410, r#"{"error":"PAIRING_CODE_UNKNOWN"}"#);
        assert_eq!(unknown.code, "PAIRING_CODE_UNKNOWN");
        assert!(unknown.message.contains("no longer valid"));

        let limited = pairing_failure(429, r#"{"error":"RATE_LIMITED"}"#);
        assert_eq!(limited.code, "RATE_LIMITED");
        assert!(limited.retryable);

        let malformed = pairing_failure(400, r#"{"error":"MALFORMED_FRAME"}"#);
        assert_eq!(malformed.code, "MALFORMED_FRAME");
        assert!(malformed.message.contains("up to date"));

        let unlabelled = pairing_failure(404, "not found");
        assert_eq!(unlabelled.code, "PAIRING_FAILED");
        assert!(unlabelled.message.contains("Nothing is listening"));
        assert!(!unlabelled.retryable);

        let non_string = pairing_failure(500, r#"{"error":123}"#);
        assert_eq!(non_string.code, "PAIRING_FAILED");
        assert_eq!(non_string.message, "The host answered with status 500.");
        assert!(non_string.retryable);

        let five_hundred = pairing_failure(503, r#"{"error":"SOMETHING"}"#);
        assert_eq!(five_hundred.code, "SOMETHING");
        assert!(five_hundred.retryable);

        assert_eq!(pairing_hello_failure(404).code, "HELLO_FAILED");
        assert!(pairing_hello_failure(404)
            .message
            .contains("Nothing is listening"));
        assert!(!pairing_hello_failure(404).retryable);
        assert!(pairing_hello_failure(502).retryable);
        assert_eq!(
            pairing_describe_status(403),
            "The host refused the request because it did not come from a trusted address."
        );
        assert_eq!(
            pairing_describe_status(401),
            "The host refused the request."
        );
        assert_eq!(
            pairing_describe_status(405),
            "The host does not accept that request."
        );
        assert_eq!(pairing_describe_status(413), "The request was too large.");
        assert_eq!(
            pairing_describe_status(418),
            "The host answered with status 418."
        );

        let direct = PairingRoute::Direct {
            authority: "10.0.0.5:19390".to_string(),
        };
        assert_eq!(
            pairing_single_route(
                Some("10.0.0.5:19390"),
                Some("https://relay.example.com/r/ABCD")
            ),
            Ok(direct.clone())
        );
        assert_eq!(
            pairing_single_route(None, Some("https://relay.example.com/r/ABCD")),
            Ok(PairingRoute::Relay {
                base_url: "https://relay.example.com/r/ABCD".to_string()
            })
        );
        let bad = pairing_single_route(None, None).expect_err("no route");
        assert_eq!(bad.code, "BAD_AUTHORITY");
        assert_eq!(bad.message, "\"\" is not an address this app can dial");
        assert_eq!(
            pairing_plan_empty_error().message,
            "the scan carries no address this app can dial"
        );
        assert_eq!(pairing_unreachable_error().code, "UNREACHABLE");
        assert_eq!(
            pairing_unreachable_error().message,
            "no route reached the host"
        );
    }

    // MARK: - Attachment uploader

    fn begin_step(sequencer: &mut UploadSequencer, chunk_bytes: i64) -> UploadStep {
        sequencer.handle_result(Some(&format!(
            r#"{{"uploadId":"up-1","chunkBytes":{chunk_bytes}}}"#
        )))
    }

    fn finish_ref(name: &str) -> String {
        format!(
            r#"{{"attachmentId":"att-1","kind":"image","name":"{name}","mediaType":"image/jpeg","byteSize":300000}}"#
        )
    }

    fn run_calls(
        sequencer: &mut UploadSequencer,
        begin: &str,
        chunk_ack: impl Fn(i64) -> String,
        finish: &str,
    ) -> (
        Vec<String>,
        Vec<f64>,
        Option<AttachmentRef>,
        Option<MizarError>,
    ) {
        let mut methods = Vec::new();
        let mut progress = Vec::new();
        let mut attachment = None;
        let mut error = None;
        while let Some(call) = sequencer.pending_call() {
            methods.push(call.method.to_string());
            let result = match call.method {
                "upload.begin" => begin.to_string(),
                "upload.chunk" => {
                    let index = call
                        .payload
                        .get("index")
                        .and_then(JsonValue::as_i64)
                        .unwrap();
                    chunk_ack(index)
                }
                "upload.finish" => finish.to_string(),
                "upload.abort" => r#"{"aborted":true}"#.to_string(),
                other => panic!("unexpected method {other}"),
            };
            let step = sequencer.handle_result(Some(&result));
            progress.extend(step.progress);
            attachment = step.attachment.clone();
            if let Some(err) = step.error.clone() {
                error = Some(err);
            }
        }
        (methods, progress, attachment, error)
    }

    #[test]
    fn uploads_in_128_kib_chunks_and_finishes() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::Image,
            "photo.jpg",
            "image/jpeg",
            vec![0xAB; 300_000],
        );
        let begin = sequencer.pending_call().expect("begin call");
        assert_eq!(begin.method, "upload.begin");
        assert_eq!(
            begin.payload.get("sessionId").and_then(JsonValue::as_str),
            Some("s-1")
        );
        assert_eq!(
            begin.payload.get("kind").and_then(JsonValue::as_str),
            Some("image")
        );
        assert_eq!(
            begin.payload.get("name").and_then(JsonValue::as_str),
            Some("photo.jpg")
        );
        assert_eq!(
            begin.payload.get("mediaType").and_then(JsonValue::as_str),
            Some("image/jpeg")
        );
        assert_eq!(
            begin.payload.get("byteSize").and_then(JsonValue::as_i64),
            Some(300_000)
        );

        let mut chunks: Vec<(i64, usize)> = Vec::new();
        let mut progress = Vec::new();
        let mut step = begin_step(&mut sequencer, 131_072);
        while let Some(call) = step.call.clone() {
            match call.method {
                "upload.chunk" => {
                    let index = call
                        .payload
                        .get("index")
                        .and_then(JsonValue::as_i64)
                        .unwrap();
                    let data = call
                        .payload
                        .get("data")
                        .and_then(JsonValue::as_str)
                        .unwrap();
                    let size = decode_base64(data).len();
                    chunks.push((index, size));
                    step =
                        sequencer.handle_result(Some(&format!(r#"{{"received":{}}}"#, index + 1)));
                }
                "upload.finish" => {
                    assert_eq!(
                        call.payload.get("uploadId").and_then(JsonValue::as_str),
                        Some("up-1")
                    );
                    step = sequencer.handle_result(Some(&finish_ref("photo.jpg")));
                }
                other => panic!("unexpected {other}"),
            }
            progress.extend(step.progress.clone());
            if step.attachment.is_some() {
                break;
            }
        }
        assert_eq!(chunks, vec![(0, 131_072), (1, 131_072), (2, 37_856)]);
        let attachment = step.attachment.expect("attachment");
        assert_eq!(attachment.attachment_id, "att-1");
        assert_eq!(attachment.kind, AttachmentKind::Image);
        assert_eq!(attachment.byte_size, 300_000);
        assert_eq!(progress.len(), 4);
        assert!(progress.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(progress.last().copied(), Some(1.0));
        assert!(sequencer.is_finished());
        assert!(!sequencer.is_failed());
    }

    #[test]
    fn uses_the_chunk_size_the_host_asked_for() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::File,
            "a.bin",
            "application/octet-stream",
            vec![7u8; 250_000],
        );
        let step = begin_step(&mut sequencer, 100_000);
        assert_eq!(
            step.call.as_ref().map(|call| call.method),
            Some("upload.chunk")
        );
        let calls = step.call.as_ref().unwrap();
        assert_eq!(
            calls.payload.get("index").and_then(JsonValue::as_i64),
            Some(0)
        );
        let mut step = sequencer.handle_result(Some(r#"{"received":1}"#));
        assert_eq!(
            step.call
                .as_ref()
                .unwrap()
                .payload
                .get("index")
                .and_then(JsonValue::as_i64),
            Some(1)
        );
        step = sequencer.handle_result(Some(r#"{"received":2}"#));
        assert_eq!(
            step.call
                .as_ref()
                .unwrap()
                .payload
                .get("index")
                .and_then(JsonValue::as_i64),
            Some(2)
        );
        step = sequencer.handle_result(Some(r#"{"received":3}"#));
        assert_eq!(step.call.as_ref().unwrap().method, "upload.finish");
    }

    #[test]
    fn an_empty_file_begins_and_finishes_without_chunks() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::File,
            "empty.txt",
            "text/plain",
            Vec::new(),
        );
        let step = begin_step(&mut sequencer, 131_072);
        assert_eq!(step.call.as_ref().unwrap().method, "upload.finish");
        let done = sequencer.handle_result(Some(&finish_ref("empty.txt")));
        assert!(done.call.is_none());
        assert_eq!(done.progress, vec![1.0]);
        assert_eq!(done.attachment.expect("attachment").attachment_id, "att-1");
    }

    #[test]
    fn default_chunk_size_is_used_when_host_says_zero() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::File,
            "a.bin",
            "application/octet-stream",
            vec![0u8; 150_000],
        );
        let step = begin_step(&mut sequencer, 0);
        let call = step.call.expect("chunk");
        let data = call
            .payload
            .get("data")
            .and_then(JsonValue::as_str)
            .unwrap();
        assert_eq!(decode_base64(data).len(), 131_072);
        let step = sequencer.handle_result(Some(r#"{"received":1}"#));
        let call = step.call.expect("last chunk");
        let data = call
            .payload
            .get("data")
            .and_then(JsonValue::as_str)
            .unwrap();
        assert_eq!(decode_base64(data).len(), 150_000 - 131_072);
    }

    #[test]
    fn aborts_on_bad_ack_and_preserves_the_first_error() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::Image,
            "photo.jpg",
            "image/jpeg",
            vec![1u8; 200_000],
        );
        let step = begin_step(&mut sequencer, 131_072);
        assert_eq!(step.call.as_ref().unwrap().method, "upload.chunk");
        let step = sequencer.handle_result(Some(r#"{"received":99}"#));
        let abort = step.call.expect("abort call");
        assert_eq!(abort.method, "upload.abort");
        assert_eq!(
            abort.payload.get("uploadId").and_then(JsonValue::as_str),
            Some("up-1")
        );
        assert!(step.error.is_none());
        let done = sequencer.handle_result(Some(r#"{"aborted":true}"#));
        assert!(done.call.is_none());
        let error = done.error.expect("error");
        assert_eq!(error.code, "UPLOAD_BAD_CHUNK");
        assert_eq!(
            error.message,
            "the host acknowledged chunk 99 after chunk 0"
        );
        assert!(!error.retryable);
        assert!(sequencer.is_failed());
    }

    #[test]
    fn missing_received_ack_is_accepted_like_swift() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::Image,
            "photo.jpg",
            "image/jpeg",
            vec![1u8; 10],
        );
        let step = begin_step(&mut sequencer, 131_072);
        assert_eq!(step.call.as_ref().unwrap().method, "upload.chunk");
        let step = sequencer.handle_result(None);
        assert_eq!(step.call.as_ref().unwrap().method, "upload.finish");
        assert_eq!(step.progress, vec![1.0]);
    }

    #[test]
    fn aborts_when_chunk_or_finish_is_refused() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::Image,
            "photo.jpg",
            "image/jpeg",
            vec![1u8; 200_000],
        );
        let _ = begin_step(&mut sequencer, 131_072);
        let step = sequencer.handle_failure(MizarError::new("UPLOAD_BAD_CHUNK", "nope", false));
        let abort = step.call.expect("abort");
        assert_eq!(abort.method, "upload.abort");
        assert_eq!(
            abort.payload.get("uploadId").and_then(JsonValue::as_str),
            Some("up-1")
        );
        // An abort's own failure does not replace the first error.
        let done = sequencer.handle_failure(MizarError::new("NETWORK", "closed", true));
        let error = done.error.expect("first error");
        assert_eq!(error.code, "UPLOAD_BAD_CHUNK");
        assert_eq!(error.message, "nope");

        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::File,
            "a.bin",
            "application/octet-stream",
            vec![2u8; 10],
        );
        let step = begin_step(&mut sequencer, 131_072);
        assert_eq!(step.call.as_ref().unwrap().method, "upload.chunk");
        let step = sequencer.handle_result(Some(r#"{"received":1}"#));
        assert_eq!(step.call.as_ref().unwrap().method, "upload.finish");
        let step = sequencer.handle_failure(MizarError::new("UPLOAD_INCOMPLETE", "missing", false));
        assert_eq!(step.call.as_ref().unwrap().method, "upload.abort");
        let done = sequencer.handle_result(Some(r#"{"aborted":true}"#));
        let error = done.error.expect("error");
        assert_eq!(error.code, "UPLOAD_INCOMPLETE");
        assert_eq!(error.message, "missing");
    }

    #[test]
    fn refused_begin_has_no_abort_and_null_finish_is_incomplete() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::File,
            "a.bin",
            "application/octet-stream",
            vec![2u8; 10],
        );
        let step = sequencer.handle_failure(MizarError::new(
            "NOT_IMPLEMENTED",
            "method not implemented",
            false,
        ));
        assert!(step.call.is_none());
        assert_eq!(step.error.expect("error").code, "NOT_IMPLEMENTED");
        assert!(sequencer.is_failed());
        assert!(sequencer.pending_call().is_none());

        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::File,
            "a.bin",
            "application/octet-stream",
            Vec::new(),
        );
        let step = begin_step(&mut sequencer, 131_072);
        assert_eq!(step.call.as_ref().unwrap().method, "upload.finish");
        let step = sequencer.handle_result(None);
        assert_eq!(step.call.as_ref().unwrap().method, "upload.abort");
        let done = sequencer.handle_result(Some("null"));
        let error = done.error.expect("error");
        assert_eq!(error.code, "UPLOAD_INCOMPLETE");
        assert_eq!(
            error.message,
            "the host did not report the finished attachment"
        );
    }

    #[test]
    fn begin_null_and_unreadable_finish_shapes_fail_as_swift_does() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::File,
            "a.bin",
            "application/octet-stream",
            Vec::new(),
        );
        let step = sequencer.handle_result(None);
        assert!(step.call.is_none());
        let error = step.error.expect("error");
        assert_eq!(error.code, "UPLOAD_FAILED");
        assert_eq!(error.message, "the host did not start the upload");

        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::File,
            "a.bin",
            "application/octet-stream",
            Vec::new(),
        );
        let _ = begin_step(&mut sequencer, 131_072);
        let step = sequencer.handle_result(Some(r#"{"attachmentId":"att-1"}"#));
        assert_eq!(step.call.as_ref().unwrap().method, "upload.abort");
        let done = sequencer.handle_result(Some("{}"));
        let error = done.error.expect("error");
        assert_eq!(error.code, "UPLOAD_INCOMPLETE");
        assert_eq!(
            error.message,
            "the host's attachment record was not readable"
        );
    }

    #[test]
    fn full_scripted_run_matches_the_swift_sequence() {
        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::Image,
            "photo.jpg",
            "image/jpeg",
            vec![0xAB; 300_000],
        );
        let (methods, progress, attachment, error) = run_calls(
            &mut sequencer,
            r#"{"uploadId":"up-1","chunkBytes":131072}"#,
            |index| format!(r#"{{"received":{}}}"#, index + 1),
            &finish_ref("photo.jpg"),
        );
        assert_eq!(
            methods,
            vec![
                "upload.begin",
                "upload.chunk",
                "upload.chunk",
                "upload.chunk",
                "upload.finish"
            ]
        );
        assert_eq!(progress.len(), 4);
        assert_eq!(progress.last().copied(), Some(1.0));
        assert_eq!(attachment.expect("ref").attachment_id, "att-1");
        assert!(error.is_none());

        let mut sequencer = UploadSequencer::new(
            "s-1",
            AttachmentKind::File,
            "empty.txt",
            "text/plain",
            Vec::new(),
        );
        let (methods, progress, attachment, error) = run_calls(
            &mut sequencer,
            r#"{"uploadId":"up-1","chunkBytes":131072}"#,
            |index| format!(r#"{{"received":{}}}"#, index + 1),
            &finish_ref("empty.txt"),
        );
        assert_eq!(methods, vec!["upload.begin", "upload.finish"]);
        assert_eq!(progress, vec![1.0]);
        assert!(attachment.is_some());
        assert!(error.is_none());
    }

    #[test]
    fn base64_matches_standard_padding() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(
            decode_base64(&base64_encode(&[0xAB; 131_072])),
            vec![0xAB; 131_072]
        );
    }
}
