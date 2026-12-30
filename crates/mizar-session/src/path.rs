//! Path identity shared by a delivered card, a narrative action, and a git entry.
//!
//! Spaces go, a leading `./` goes, and a non-empty workspace root is stripped so
//! `/repo/a/b.swift` and `a/b.swift` are the same file. Case is preserved: the
//! host owns filesystem case.

/// `SessionFilesAggregator.normalizePath`.
pub fn normalize_path(raw: &str, workspace_root: Option<&str>) -> String {
    let mut value = strip_dot_slash(raw.trim().to_string());
    if let Some(root) = normalized_root(workspace_root) {
        if value == root {
            return String::new();
        }
        let prefix = format!("{root}/");
        if let Some(stripped) = value.strip_prefix(&prefix) {
            value = stripped.to_string();
        }
    }
    strip_dot_slash(value)
}

pub(crate) fn last_path_component(path: &str) -> &str {
    if path.is_empty() {
        return "";
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    match trimmed.rfind('/') {
        Some(index) => &trimmed[index + 1..],
        None => trimmed,
    }
}

/// One trailing slash, then the last component, matching `NSString` after the
/// single `dropLast` in `SessionFilesAggregator.split`.
pub(crate) fn split_path(path: &str) -> (String, Option<String>) {
    let value = path.strip_suffix('/').unwrap_or(path);
    let file_name = last_path_component(value);
    let directory = deleting_last_path_component(value);
    let shown = if directory.is_empty() || directory == "." {
        None
    } else {
        Some(directory)
    };
    let name = if file_name.is_empty() {
        path.to_string()
    } else {
        file_name.to_string()
    };
    (name, shown)
}

fn deleting_last_path_component(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        Some(0) => "/".to_string(),
        Some(index) => trimmed[..index].to_string(),
        None => String::new(),
    }
}

fn strip_dot_slash(mut value: String) -> String {
    while value.starts_with("./") {
        value.replace_range(..2, "");
    }
    value
}

fn normalized_root(workspace_root: Option<&str>) -> Option<String> {
    let trimmed = workspace_root?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut root = trimmed.to_string();
    while root.len() > 1 && root.ends_with('/') {
        root.pop();
    }
    let root = strip_dot_slash(root);
    if root.is_empty() {
        None
    } else {
        Some(root)
    }
}
