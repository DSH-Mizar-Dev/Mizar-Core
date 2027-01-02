//! Dial URLs from iOS `PairingURI`.
//!
//! The host is checked on purpose. `ws:///path` is a URL with an empty host, and
//! dialling it fails later with a transport error that does not say why.

use crate::wire::{NET_SIGNAL_PATH, WEB_SOCKET_PATH};

/// Whether a relay base can be dialled. Only `http` and `https` with a host.
pub fn is_usable_base_url(value: &str) -> bool {
    parse_absolute(value).is_some_and(|url| matches!(url.scheme.as_str(), "http" | "https"))
}

/// WebSocket URL for a direct `host:port`. `None` when the authority has no host.
pub fn web_socket_url(authority: &str, secure: bool) -> Option<String> {
    let scheme = if secure { "wss" } else { "ws" };
    url_for_authority(authority, WEB_SOCKET_PATH, scheme)
}

/// HTTP URL for a direct `host:port` and a path that begins with `/`.
pub fn http_url(authority: &str, path: &str, secure: bool) -> Option<String> {
    let scheme = if secure { "https" } else { "http" };
    url_for_authority(authority, path, scheme)
}

/// Tunnel WebSocket for a relay room. `https` becomes `wss`, `http` becomes `ws`.
pub fn relay_web_socket_url(base_url: &str) -> Option<String> {
    relay_url(base_url, WEB_SOCKET_PATH)
}

/// Signaling socket for the same room. A punch ends; the tunnel does not.
pub fn relay_signal_web_socket_url(base_url: &str) -> Option<String> {
    relay_url(base_url, NET_SIGNAL_PATH)
}

/// HTTP URL under a relay room. The path is appended as written, including a
/// double slash when the base already ends in `/`.
pub fn relay_http_url(base_url: &str, path: &str) -> Option<String> {
    let url = parse_absolute(base_url)?;
    if !matches!(url.scheme.as_str(), "http" | "https") {
        return None;
    }
    Some(format!(
        "{}://{}{}{}",
        url.scheme, url.authority, url.path, path
    ))
}

fn url_for_authority(authority: &str, path: &str, scheme: &str) -> Option<String> {
    let trimmed = trim_spaces(authority);
    if trimmed.is_empty() || !authority_has_host(trimmed) {
        return None;
    }
    Some(format!("{scheme}://{trimmed}{path}"))
}

fn relay_url(base_url: &str, path: &str) -> Option<String> {
    let url = parse_absolute(base_url)?;
    let scheme = match url.scheme.as_str() {
        "https" => "wss",
        "http" => "ws",
        _ => return None,
    };
    let room = url.path.trim_end_matches('/');
    Some(format!("{scheme}://{}{room}{path}", url.authority))
}

fn trim_spaces(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() && c != '\n' && c != '\r')
}

fn authority_has_host(authority: &str) -> bool {
    if authority
        .chars()
        .any(|c| c.is_whitespace() || c == '#' || c == '?' || c == '\\')
    {
        return false;
    }
    host_of(authority).is_some_and(|host| !host.is_empty())
}

fn host_of(authority: &str) -> Option<&str> {
    let after_user = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    if let Some(rest) = after_user.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        if host.is_empty() {
            return None;
        }
        return Some(host);
    }
    let host = after_user.split([':', '/']).next().unwrap_or("");
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

struct AbsoluteUrl<'a> {
    scheme: String,
    authority: &'a str,
    path: &'a str,
}

fn parse_absolute(value: &str) -> Option<AbsoluteUrl<'_>> {
    let (scheme, rest) = value.split_once("://")?;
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
    if !authority_has_host(authority) {
        return None;
    }
    Some(AbsoluteUrl {
        scheme: scheme.to_ascii_lowercase(),
        authority,
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_socket_and_http() {
        assert_eq!(
            web_socket_url("100.64.0.1:19390", false).as_deref(),
            Some("ws://100.64.0.1:19390/mizar/v1/ws")
        );
        assert_eq!(
            web_socket_url("100.64.0.1:19390", true).as_deref(),
            Some("wss://100.64.0.1:19390/mizar/v1/ws")
        );
        assert_eq!(
            http_url("10.0.0.1:19390", "/mizar/v1/pair", false).as_deref(),
            Some("http://10.0.0.1:19390/mizar/v1/pair")
        );
        assert_eq!(
            web_socket_url("[fd7a:115c:a1e0::1]:19390", false).as_deref(),
            Some("ws://[fd7a:115c:a1e0::1]:19390/mizar/v1/ws")
        );
    }

    #[test]
    fn bad_authority_is_not_dialable() {
        assert_eq!(web_socket_url("", false), None);
        assert_eq!(web_socket_url("   ", false), None);
        assert_eq!(web_socket_url("has spaces", false), None);
        assert_eq!(web_socket_url("[]:19390", false), None);
    }

    #[test]
    fn relay_keeps_the_room_and_drops_query() {
        assert_eq!(
            relay_web_socket_url("https://relay.example.com/r/ROOM").as_deref(),
            Some("wss://relay.example.com/r/ROOM/mizar/v1/ws")
        );
        assert_eq!(
            relay_web_socket_url("https://relay.example.com/r/WBKW0NZVT5QZ/").as_deref(),
            Some("wss://relay.example.com/r/WBKW0NZVT5QZ/mizar/v1/ws")
        );
        assert_eq!(
            relay_web_socket_url("https://relay.example.com/r/ROOM?token=1#frag").as_deref(),
            Some("wss://relay.example.com/r/ROOM/mizar/v1/ws")
        );
        assert_eq!(
            relay_signal_web_socket_url("http://127.0.0.1:8787/r/R").as_deref(),
            Some("ws://127.0.0.1:8787/r/R/mizar-net/signal")
        );
        assert_eq!(
            relay_http_url("https://relay.example.com/r/ROOM", "/mizar/v1/pair").as_deref(),
            Some("https://relay.example.com/r/ROOM/mizar/v1/pair")
        );
    }

    #[test]
    fn unusable_bases() {
        assert!(is_usable_base_url("http://127.0.0.1:8787/r/R"));
        assert!(is_usable_base_url("https://relay.example.com/r/ROOM"));
        assert!(!is_usable_base_url("file:///etc/passwd"));
        assert!(!is_usable_base_url("javascript:alert(1)"));
        assert!(!is_usable_base_url("rdp://host/x"));
        assert!(!is_usable_base_url("https:///missing-host"));
        assert_eq!(relay_web_socket_url("file:///etc/passwd"), None);
    }
}
