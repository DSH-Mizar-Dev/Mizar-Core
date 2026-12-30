//! Whether a direct address is the operator's own network.
//!
//! Port of `LocalNetwork.swift`. Loopback is deliberately not local: on the
//! simulator it is the test fixture, and counting it would treat every UI test
//! as a LAN session.

/// The host part of an authority, lowercased, without brackets or a zone index.
///
/// One colon separates a port. Two or more colons are an unbracketed IPv6
/// literal, left intact. An unclosed `[` is unreadable.
pub fn host_of(authority: &str) -> Option<String> {
    let trimmed = authority.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut raw = if let Some(rest) = trimmed.strip_prefix('[') {
        let end = rest.find(']')?;
        rest[..end].to_string()
    } else if trimmed.bytes().filter(|byte| *byte == b':').count() == 1 {
        let colon = trimmed.rfind(':').unwrap_or(trimmed.len());
        trimmed[..colon].to_string()
    } else {
        trimmed.to_string()
    };
    if let Some(zone) = raw.find('%') {
        raw.truncate(zone);
    }
    let raw = raw.trim_matches('.').to_lowercase();
    if raw.is_empty() {
        None
    } else {
        Some(raw)
    }
}

fn is_loopback_host(host: &str) -> bool {
    if matches!(host, "localhost" | "::1" | "::" | "0.0.0.0") {
        return true;
    }
    if host.starts_with("127.") {
        return true;
    }
    if let Some(mapped) = host.strip_prefix("::ffff:") {
        return is_loopback_host(mapped);
    }
    false
}

/// Whether an authority is a local-network route.
pub fn is_local(authority: &str) -> bool {
    host_of(authority).is_some_and(|host| !is_loopback_host(&host))
}

/// Whether an authority dials this device itself.
pub fn is_loopback(authority: &str) -> bool {
    host_of(authority).is_some_and(|host| is_loopback_host(&host))
}

/// Why an authority is not a local-network route, when it is not.
///
/// An unreadable authority and a loopback address are different answers.
/// A local address returns `None`.
pub fn reason_not_local(authority: &str) -> Option<&'static str> {
    match host_of(authority) {
        None => Some("unreadable address"),
        Some(host) if is_loopback_host(&host) => Some("loopback address"),
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &[&str] = &[
        "192.168.1.42:19390",
        "10.0.0.5:19390",
        "172.16.31.7:19390",
        "169.254.11.2:19390",
        "100.64.0.9:19390",
        "Shirazus-Mac-mini.local:19390",
        "my-computer:19390",
        "fe80::1:19390",
        "[fe80::1%en0]:19390",
        "[fd00::42]:19390",
    ];

    const LOOPBACK: &[&str] = &[
        "127.0.0.1:19395",
        "127.1.2.3:19390",
        "localhost:19395",
        "LOCALHOST:19395",
        "[::1]:19395",
        "0.0.0.0:19390",
        "[::ffff:127.0.0.1]:19390",
    ];

    #[test]
    fn direct_is_local() {
        for authority in LOCAL {
            assert!(is_local(authority), "{authority}");
            assert!(!is_loopback(authority), "{authority}");
        }
    }

    #[test]
    fn loopback_is_not_local() {
        for authority in LOOPBACK {
            assert!(!is_local(authority), "{authority}");
            assert!(is_loopback(authority), "{authority}");
        }
    }

    #[test]
    fn empty_or_unreadable_is_not_local() {
        assert!(!is_local(""));
        assert!(!is_local("   "));
        assert!(!is_local("[fe80::1"));
        assert_eq!(reason_not_local(""), Some("unreadable address"));
        assert_eq!(reason_not_local("   "), Some("unreadable address"));
    }

    #[test]
    fn reason_explains_the_refusal() {
        assert_eq!(reason_not_local("127.0.0.1:1"), Some("loopback address"));
        assert_eq!(reason_not_local("192.168.1.2:1"), None);
    }
}
