//! Relay tier URL helpers and preferred-host selection.

use std::sync::Mutex;

const FREE: &str = "https://dshmizar.shirazu-nagisa.com";
const PAID: &str = "https://dshmizar-1.shirazu-nagisa.com:8443";

struct ParsedUrl<'a> {
    scheme: String,
    host: String,
    port: Option<String>,
    path: &'a str,
    authority: &'a str,
}

fn parse_url(value: &str) -> Option<ParsedUrl<'_>> {
    let trimmed = value.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    if scheme.is_empty() {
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
    let after_user = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    let (host, port) = if let Some(rest) = after_user.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        let remainder = &rest[end + 1..];
        let port = remainder.strip_prefix(':').map(str::to_string);
        (host.to_string(), port)
    } else if let Some((host, port)) = after_user.rsplit_once(':') {
        (host.to_string(), Some(port.to_string()))
    } else {
        (after_user.to_string(), None)
    };
    if host.is_empty() {
        return None;
    }
    if let Some(port) = &port {
        if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    Some(ParsedUrl {
        scheme: scheme.to_ascii_lowercase(),
        host: host.to_ascii_lowercase(),
        port,
        path,
        authority,
    })
}

pub(crate) fn canonical_origin(value: &str) -> Option<String> {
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

pub(crate) fn alternate(base_url: &str) -> Option<String> {
    let origin = canonical_origin(base_url)?;
    let other = match origin.as_str() {
        FREE => PAID,
        PAID => FREE,
        _ => return None,
    };
    let parsed = parse_url(base_url)?;
    Some(format!("{other}{}", parsed.path))
}

pub(crate) fn rebased(base_url: &str, origin: &str) -> Option<String> {
    let base = parse_url(base_url)?;
    let target = parse_url(origin)?;
    let scheme = target.scheme;
    let host = if target.host.contains(':') && !target.host.starts_with('[') {
        format!("[{}]", target.host)
    } else {
        target.host
    };
    let port = target
        .port
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    let _ = base.authority;
    Some(format!("{scheme}://{host}{port}{}", base.path))
}

pub(crate) fn preferred_host_index(
    host_ids: &[String],
    paired_at_ms: &[i64],
    last_opened_id: Option<&str>,
) -> i64 {
    if let Some(last) = last_opened_id {
        if let Some(index) = host_ids.iter().position(|id| id == last) {
            return index as i64;
        }
    }
    let mut best: Option<(usize, i64)> = None;
    for (index, value) in paired_at_ms.iter().enumerate() {
        match best {
            None => best = Some((index, *value)),
            Some((_, previous)) if *value > previous => best = Some((index, *value)),
            _ => {}
        }
    }
    best.map(|(index, _)| index as i64).unwrap_or(-1)
}

pub(crate) const FREE_BASE_URL: &str = FREE;
pub(crate) const PAID_BASE_URL: &str = PAID;
pub(crate) const UNIFIED_BASE_URL: &str = "https://dshmizar-1.shirazu-nagisa.com";

/// Process-wide self-hosted relay override and tier classification.
#[derive(uniffi::Object)]
pub struct RelayTierCore {
    custom_origin: Mutex<Option<String>>,
}

#[uniffi::export]
impl RelayTierCore {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            custom_origin: Mutex::new(None),
        }
    }

    /// Free relay origin.
    pub fn free_base_url(&self) -> String {
        FREE_BASE_URL.to_string()
    }

    /// Account relay origin on its historical port.
    pub fn paid_base_url(&self) -> String {
        PAID_BASE_URL.to_string()
    }

    /// Account relay origin used by every plan.
    pub fn unified_base_url(&self) -> String {
        UNIFIED_BASE_URL.to_string()
    }

    /// Origin the tunnel should use for an account.
    pub fn base_url(&self, paid: bool) -> String {
        let _ = paid;
        if let Some(origin) = lock(&self.custom_origin).clone() {
            return origin;
        }
        UNIFIED_BASE_URL.to_string()
    }

    /// Set or clear the self-hosted origin override.
    pub fn set_custom_origin(&self, origin: Option<String>) {
        let trimmed = origin.map(|value| value.trim().to_string());
        let next = trimmed.filter(|value| !value.is_empty());
        *lock(&self.custom_origin) = next;
    }

    /// Current self-hosted origin override.
    pub fn custom_origin(&self) -> Option<String> {
        lock(&self.custom_origin).clone()
    }

    /// Whether an origin or room URL belongs to the configured self-hosted relay.
    pub fn is_self_hosted(&self, base_url: String) -> bool {
        let Some(custom) = lock(&self.custom_origin).clone() else {
            return false;
        };
        let Some(origin) = canonical_origin(&base_url) else {
            return false;
        };
        let Some(configured) = canonical_origin(&custom) else {
            return false;
        };
        origin == configured
    }

    /// Whether an origin is one of the public relays.
    pub fn is_public_relay(&self, base_url: String) -> bool {
        if self.is_self_hosted(base_url.clone()) {
            return false;
        }
        let Some(origin) = canonical_origin(&base_url) else {
            return false;
        };
        origin == FREE || origin == PAID || origin == UNIFIED_BASE_URL
    }

    /// Whether an origin is the account relay.
    pub fn is_paid_relay(&self, base_url: String) -> bool {
        if self.is_self_hosted(base_url.clone()) {
            return false;
        }
        let Some(origin) = canonical_origin(&base_url) else {
            return false;
        };
        origin == PAID || origin == UNIFIED_BASE_URL
    }
}

impl Default for RelayTierCore {
    fn default() -> Self {
        Self::new()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_core_handles_custom_origin_and_classes() {
        let tier = RelayTierCore::new();
        assert_eq!(tier.base_url(true), UNIFIED_BASE_URL);
        assert_eq!(tier.base_url(false), UNIFIED_BASE_URL);
        assert!(tier.is_public_relay(FREE.to_string()));
        assert!(tier.is_public_relay(format!("{FREE}/r/ROOM")));
        assert!(tier.is_paid_relay(format!("{PAID}/r/ROOM")));
        assert!(tier.is_paid_relay(format!("{UNIFIED_BASE_URL}/r/ROOM")));
        assert!(!tier.is_paid_relay(FREE.to_string()));
        assert!(!tier.is_public_relay("https://relay.example.com/r/ROOM".to_string()));
        assert!(!tier.is_public_relay("ftp://dshmizar.shirazu-nagisa.com".to_string()));
        tier.set_custom_origin(Some("  https://relay.example.com  ".into()));
        assert_eq!(
            tier.custom_origin().as_deref(),
            Some("https://relay.example.com")
        );
        assert_eq!(tier.base_url(false), "https://relay.example.com");
        assert!(tier.is_self_hosted("https://relay.example.com/r/ROOM".into()));
        assert!(!tier.is_public_relay("https://relay.example.com/r/ROOM".into()));
        tier.set_custom_origin(Some("   ".into()));
        assert_eq!(tier.custom_origin(), None);
        assert_eq!(tier.base_url(false), UNIFIED_BASE_URL);
    }

    #[test]
    fn canonical_and_alternate_relays() {
        assert_eq!(
            canonical_origin("https://DSHMizar.shirazu-nagisa.com/r/ROOM").as_deref(),
            Some(FREE)
        );
        assert_eq!(canonical_origin("ftp://dshmizar.shirazu-nagisa.com"), None);
        assert_eq!(
            alternate("https://dshmizar.shirazu-nagisa.com/r/ROOM1").as_deref(),
            Some("https://dshmizar-1.shirazu-nagisa.com:8443/r/ROOM1")
        );
        assert_eq!(
            alternate("https://dshmizar-1.shirazu-nagisa.com:8443/r/ROOM1").as_deref(),
            Some("https://dshmizar.shirazu-nagisa.com/r/ROOM1")
        );
        assert_eq!(alternate(FREE).as_deref(), Some(PAID));
        assert_eq!(alternate("https://relay.example.com/r/ROOM1"), None);
        assert_eq!(
            rebased("https://dshmizar.shirazu-nagisa.com/r/ROOM1", PAID).as_deref(),
            Some("https://dshmizar-1.shirazu-nagisa.com:8443/r/ROOM1")
        );
        assert_eq!(
            rebased(
                "https://dshmizar.shirazu-nagisa.com/r/ROOM1",
                "https://dshmizar-1.shirazu-nagisa.com:8443/"
            )
            .as_deref(),
            Some("https://dshmizar-1.shirazu-nagisa.com:8443/r/ROOM1")
        );
    }

    #[test]
    fn prefers_remembered_then_latest_pairing() {
        let ids = vec!["a".to_string(), "b".to_string()];
        let times = vec![10, 20];
        assert_eq!(preferred_host_index(&ids, &times, Some("a")), 0);
        assert_eq!(preferred_host_index(&ids, &times, Some("missing")), 1);
        assert_eq!(preferred_host_index(&ids, &times, None), 1);
        assert_eq!(preferred_host_index(&[], &[], None), -1);
    }
}
