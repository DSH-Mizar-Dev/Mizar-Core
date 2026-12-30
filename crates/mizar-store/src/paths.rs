//! Path pieces shared with the iOS caches.
//!
//! Conversation, preview, and stash ids use `[^A-Za-z0-9._-]` → `_`.
//! Sent media uses a different rule: every other scalar becomes `_` plus its
//! hex code point. A component that would be `.` or `..` is renamed so
//! `Path::join` cannot leave the cache directory.

use std::path::{Path, PathBuf};

pub(crate) fn is_conservative(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-'
}

/// `NSString.lastPathComponent`, including the trailing-slash and `/` cases.
pub(crate) fn last_path_component(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.is_empty() { "" } else { "/" };
    }
    match trimmed.rfind('/') {
        Some(index) => &trimmed[index + 1..],
        None => trimmed,
    }
}

pub(crate) fn conversation_file_name(session_id: &str) -> String {
    let mut safe = String::new();
    for ch in session_id.chars() {
        if is_conservative(ch) {
            safe.push(ch);
        } else {
            safe.push('_');
        }
    }
    format!("{safe}.json")
}

pub(crate) fn conversation_path(directory: &Path, session_id: &str) -> PathBuf {
    directory.join(conversation_file_name(session_id))
}

/// Preview directory component: regex replace, trim `.`, cap at 60, else `file`.
pub(crate) fn sanitize_preview(value: &str) -> String {
    let mut safe = String::new();
    for ch in value.chars() {
        if is_conservative(ch) {
            safe.push(ch);
        } else {
            safe.push('_');
        }
    }
    let bounded: String = safe.trim_matches('.').chars().take(60).collect();
    if bounded.is_empty() {
        "file".to_string()
    } else {
        bounded
    }
}

/// Stash directory component. Empty becomes `unnamed`. `.` and `..` do too.
pub(crate) fn escape_stash(value: &str) -> String {
    if value.is_empty() {
        return "unnamed".to_string();
    }
    let mut safe = String::new();
    for ch in value.chars() {
        if is_conservative(ch) {
            safe.push(ch);
        } else {
            safe.push('_');
        }
    }
    if safe.is_empty() || safe == "." || safe == ".." {
        "unnamed".to_string()
    } else {
        safe
    }
}

/// Sent-media session directory. Dots are escaped; empty becomes `session`.
pub(crate) fn sent_media_component(raw: &str) -> String {
    if raw.is_empty() {
        return "session".to_string();
    }
    let mut result = String::new();
    for scalar in raw.chars() {
        if scalar.is_ascii() && (scalar.is_ascii_alphanumeric() || scalar == '-' || scalar == '_') {
            result.push(scalar);
        } else {
            let code = u32::from(scalar);
            result.push_str(&format!("_{code:04X}"));
        }
    }
    if result.is_empty() {
        "session".to_string()
    } else {
        result
    }
}

/// Last path piece that cannot be `.`, `..`, or a separator.
pub(crate) fn safe_file_name(file_name: &str) -> String {
    let base = last_path_component(file_name);
    if base.is_empty() || base == "." || base == ".." || base.contains('/') {
        "file".to_string()
    } else {
        base.to_string()
    }
}
