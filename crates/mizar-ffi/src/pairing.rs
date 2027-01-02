//! Pairing URI build/parse and dial URL helpers from `PairingURI.swift`.

use mizar_protocol::{
    http_url, is_usable_base_url, relay_http_url, relay_signal_web_socket_url,
    relay_web_socket_url, web_socket_url,
};

use crate::route::normalize_origin;

#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct PairingTargetInfo {
    pub authority: Option<String>,
    pub code: String,
    pub host_name: Option<String>,
    pub protocol_version: Option<i64>,
    pub base_url: Option<String>,
}

const PREFIX: &str = "mizar://pair";

fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        let ch = *byte;
        let keep = ch.is_ascii_alphanumeric()
            || matches!(
                ch,
                b'-' | b'.' | b'_' | b'~' | b'\'' | b'!' | b'(' | b')' | b'*' | b':' | b'/' | b'?'
            );
        if keep {
            out.push(ch as char);
        } else {
            out.push_str(&format!("%{ch:02X}"));
        }
    }
    out
}

fn decode_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return None;
                }
                let high = hex(bytes[index + 1])?;
                let low = hex(bytes[index + 2])?;
                out.push(high * 16 + low);
                index += 3;
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn build_uri(
    authority: &str,
    code: &str,
    host_name: &str,
    protocol_version: i64,
    base_url: Option<&str>,
) -> Option<String> {
    let base_url = base_url.unwrap_or("");
    if authority.is_empty() && base_url.is_empty() {
        return None;
    }
    let mut items: Vec<(&str, String)> = Vec::new();
    if !authority.is_empty() {
        items.push(("h", authority.to_string()));
    }
    if !base_url.is_empty() {
        items.push(("u", base_url.to_string()));
    }
    items.push(("c", code.to_string()));
    items.push(("n", host_name.to_string()));
    items.push(("v", protocol_version.to_string()));
    let query = items
        .into_iter()
        .map(|(name, value)| format!("{name}={}", encode_component(&value)))
        .collect::<Vec<_>>()
        .join("&");
    Some(format!("{PREFIX}?{query}"))
}

fn trim_query_value(value: &str) -> String {
    value
        .trim_matches(|c: char| c == ' ' || c == '\t')
        .to_string()
}

pub(crate) fn parse_uri(input: &str) -> Option<PairingTargetInfo> {
    let trimmed = input.trim();
    let prefix = format!("{PREFIX}?");
    let query = trimmed.strip_prefix(&prefix)?;
    let mut values: Vec<(String, String)> = Vec::new();
    for part in query.split('&') {
        if part.is_empty() {
            continue;
        }
        let (name, raw_value) = match part.split_once('=') {
            Some((name, value)) => (name, value),
            None => (part, ""),
        };
        let name = decode_component(name)?;
        let value = decode_component(raw_value)?;
        values.push((name, value));
    }
    let value = |name: &str| -> Option<String> {
        values
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| trim_query_value(value))
    };
    let authority = value("h").unwrap_or_default();
    let base_url = value("u").unwrap_or_default();
    let code = value("c")?;
    if code.is_empty() {
        return None;
    }
    if authority.is_empty() && base_url.is_empty() {
        return None;
    }
    if !base_url.is_empty() && !is_usable_base_url(&base_url) {
        return None;
    }
    Some(PairingTargetInfo {
        authority: (!authority.is_empty()).then_some(authority),
        code,
        host_name: value("n"),
        protocol_version: value("v").and_then(|value| value.parse::<i64>().ok()),
        base_url: (!base_url.is_empty()).then_some(base_url),
    })
}

pub(crate) fn self_hosted(
    origin: &str,
    room: &str,
    code: &str,
    name: Option<&str>,
) -> Option<PairingTargetInfo> {
    let origin = normalize_origin(origin)?;
    let room = room.trim();
    let code = code.trim();
    if room.is_empty()
        || !room
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '~' | '-'))
        || code.is_empty()
    {
        return None;
    }
    let base = format!("{origin}/r/{room}");
    let mut query = format!("u={}&c={}", encode_component(&base), encode_component(code));
    if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
        query.push_str(&format!("&n={}", encode_component(name)));
    }
    query.push_str("&v=1");
    parse_uri(&format!("{PREFIX}?{query}"))
}

pub(crate) fn build_url(authority: &str, path: &str, scheme: &str) -> Option<String> {
    let trimmed = authority.trim_matches(|c: char| c == ' ' || c == '\t');
    if trimmed.is_empty() {
        return None;
    }
    let candidate = format!("{scheme}://{trimmed}{path}");
    // A URL scheme must be http/https/ws/wss; host checked like dial.rs.
    match scheme {
        "ws" | "wss" => web_socket_url(trimmed, scheme == "wss").filter(|_| path == "/mizar/v1/ws"),
        "http" | "https" => http_url(trimmed, path, scheme == "https"),
        _ => Some(candidate),
    }
}

pub(crate) fn relay_ws(base_url: &str, path: &str) -> Option<String> {
    if path == "/mizar/v1/ws" {
        relay_web_socket_url(base_url)
    } else if path == "/mizar/v1/net/signal" {
        relay_signal_web_socket_url(base_url)
    } else {
        let base = relay_web_socket_url(base_url)?;
        let root = base.strip_suffix("/mizar/v1/ws")?;
        Some(format!("{root}{path}"))
    }
}

pub(crate) fn relay_http(base_url: &str, path: &str) -> Option<String> {
    relay_http_url(base_url, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_parses_every_field() {
        let uri = build_uri("100.64.0.1:19390", "AB2C-D3EF", "shirazu-mac", 1, None).expect("uri");
        let target = parse_uri(&uri).expect("parse");
        assert_eq!(target.authority.as_deref(), Some("100.64.0.1:19390"));
        assert_eq!(target.code, "AB2C-D3EF");
        assert_eq!(target.host_name.as_deref(), Some("shirazu-mac"));
        assert_eq!(target.protocol_version, Some(1));
        assert_eq!(target.base_url, None);
    }

    #[test]
    fn handles_ipv6_escaping_and_relay() {
        let uri = build_uri(
            "[fd7a:115c:a1e0::1]:19390",
            "AB2C-D3EF",
            "Shirazu's MacBook Pro",
            1,
            Some("https://relay.example.com/r/ROOM"),
        )
        .expect("uri");
        let target = parse_uri(&uri).expect("parse");
        assert_eq!(target.host_name.as_deref(), Some("Shirazu's MacBook Pro"));
        assert_eq!(
            target.base_url.as_deref(),
            Some("https://relay.example.com/r/ROOM")
        );
        assert!(parse_uri("mizar://pair?u=file:///etc/passwd&c=C&v=1").is_none());
        assert!(parse_uri("https://example.com").is_none());
    }

    #[test]
    fn self_hosted_and_urls() {
        let target = self_hosted(
            " https://relay.example.com/ ",
            "ROOM1",
            " K7QP-3M2X ",
            Some("Office Mac"),
        )
        .expect("target");
        assert_eq!(
            target.base_url.as_deref(),
            Some("https://relay.example.com/r/ROOM1")
        );
        assert_eq!(target.code, "K7QP-3M2X");
        assert!(self_hosted("http://relay.example.com", "ROOM1", "123", None).is_none());
        assert_eq!(
            build_url("100.64.0.1:19390", "/mizar/v1/ws", "ws").as_deref(),
            Some("ws://100.64.0.1:19390/mizar/v1/ws")
        );
        assert!(build_url("has spaces", "/mizar/v1/ws", "ws").is_none());
        assert_eq!(
            relay_http("https://relay.example.com/r/ROOM", "/mizar/v1/pair").as_deref(),
            Some("https://relay.example.com/r/ROOM/mizar/v1/pair")
        );
    }
}
