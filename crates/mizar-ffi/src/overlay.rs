//! Offline stash session overlay logic and scoped file paths.

use std::collections::BTreeMap;

use mizar_protocol::{parse_json, sha256, JsonValue};

pub(crate) fn title(body: &str) -> String {
    let trimmed = body.trim();
    let first_line = trimmed
        .split(['\n', '\r'])
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(trimmed);
    let chars: Vec<char> = first_line.chars().collect();
    if chars.len() > 80 {
        chars[..80].iter().collect()
    } else {
        first_line.to_string()
    }
}

fn string<'a>(map: &'a BTreeMap<String, JsonValue>, key: &'static str) -> Result<&'a str, ()> {
    match map.get(key) {
        Some(JsonValue::String(text)) => Ok(text),
        _ => Err(()),
    }
}

fn i64_value(map: &BTreeMap<String, JsonValue>, key: &str) -> Option<i64> {
    match map.get(key) {
        Some(JsonValue::Integer(value)) => Some(*value),
        Some(JsonValue::Number(value)) if value.fract() == 0.0 => Some(*value as i64),
        _ => None,
    }
}

fn number_value(value: &JsonValue) -> Option<f64> {
    match value {
        JsonValue::Integer(value) => Some(*value as f64),
        JsonValue::Number(value) => Some(*value),
        _ => None,
    }
}

fn body_text(entries: &JsonValue) -> Option<String> {
    let JsonValue::Array(entries) = entries else {
        return None;
    };
    let mut final_interval: Option<i64> = None;
    for entry in entries {
        let JsonValue::Object(map) = entry else {
            continue;
        };
        if matches!(map.get("final"), Some(JsonValue::Bool(true))) {
            final_interval = i64_value(map, "interval");
        }
    }
    let final_interval = final_interval?;
    let mut text = String::new();
    for entry in entries {
        let JsonValue::Object(map) = entry else {
            continue;
        };
        if i64_value(map, "interval") == Some(final_interval) {
            if let Some(JsonValue::String(part)) = map.get("text") {
                text.push_str(part);
            }
        }
    }
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

fn string_array(text: &str) -> Result<Vec<String>, ()> {
    let root = parse_json(text).map_err(|_| ())?;
    match root {
        JsonValue::Array(items) => items
            .into_iter()
            .map(|value| match value {
                JsonValue::String(text) => Ok(text),
                _ => Err(()),
            })
            .collect(),
        _ => Err(()),
    }
}

pub(crate) fn entries_json(
    turns_json: &str,
    excluded_json: &str,
    stored_at_ms: i64,
) -> Result<String, ()> {
    let excluded = string_array(excluded_json)?;
    let root = parse_json(turns_json).map_err(|_| ())?;
    let JsonValue::Array(turns) = root else {
        return Err(());
    };
    let mut latest: BTreeMap<String, (f64, String)> = BTreeMap::new();
    for turn in &turns {
        let JsonValue::Object(map) = turn else {
            continue;
        };
        let Ok(session_id) = string(map, "sessionId") else {
            continue;
        };
        if session_id.is_empty() || excluded.iter().any(|id| id == session_id) {
            continue;
        }
        let ended_at = i64_value(map, "endedAt").unwrap_or(0);
        if ended_at <= 0 {
            continue;
        }
        let Some(body) = map.get("entries").and_then(body_text) else {
            continue;
        };
        let title = title(&body);
        let updated_at = ended_at as f64;
        if let Some((existing, _)) = latest.get(session_id) {
            if *existing >= updated_at {
                continue;
            }
        }
        latest.insert(session_id.to_string(), (updated_at, title));
    }
    let items = latest
        .into_iter()
        .map(|(session_id, (updated_at, title))| {
            let mut object = BTreeMap::new();
            object.insert("sessionId".into(), JsonValue::String(session_id));
            object.insert("updatedAt".into(), JsonValue::Number(updated_at));
            object.insert("title".into(), JsonValue::String(title));
            object.insert("storedAtMs".into(), JsonValue::Integer(stored_at_ms));
            JsonValue::Object(object)
        })
        .collect();
    Ok(JsonValue::Array(items).to_json())
}

pub(crate) fn merged_list_json(host_json: &str, overlay_json: &str) -> Result<String, ()> {
    let host_root = parse_json(host_json).map_err(|_| ())?;
    let overlay_root = parse_json(overlay_json).map_err(|_| ())?;
    let (JsonValue::Array(host), JsonValue::Array(overlay)) = (host_root, overlay_root) else {
        return Err(());
    };
    let mut host_ids = std::collections::BTreeSet::new();
    for row in &host {
        if let JsonValue::Object(map) = row {
            if let Ok(session_id) = string(map, "sessionId") {
                host_ids.insert(session_id.to_string());
            }
        }
    }
    let mut combined: Vec<(f64, usize, JsonValue)> = Vec::new();
    for (index, row) in host.iter().enumerate() {
        let JsonValue::Object(map) = row else {
            continue;
        };
        let updated = map.get("updatedAt").and_then(number_value).unwrap_or(0.0);
        combined.push((updated, index, row.clone()));
    }
    let mut offset = host.len();
    for row in overlay {
        let JsonValue::Object(map) = &row else {
            continue;
        };
        let Ok(session_id) = string(map, "sessionId") else {
            continue;
        };
        if host_ids.contains(session_id) {
            continue;
        }
        let updated = map.get("updatedAt").and_then(number_value).unwrap_or(0.0);
        combined.push((updated, offset, row.clone()));
        offset += 1;
    }
    combined.sort_by(|left, right| {
        right
            .0
            .partial_cmp(&left.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(left.1.cmp(&right.1))
    });
    Ok(JsonValue::Array(combined.into_iter().map(|(_, _, row)| row).collect()).to_json())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn scoped_path(directory: &str, host_id: &str, scope_key: &str) -> String {
    let host = hex(&sha256(host_id.as_bytes()));
    let scope = hex(&sha256(scope_key.as_bytes()));
    format!("{directory}/{host}/{scope}.json")
}

pub(crate) fn legacy_path(directory: &str, host_id: &str) -> String {
    let mut safe = String::new();
    for ch in host_id.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            safe.push(ch);
        } else {
            safe.push('_');
        }
    }
    if safe.is_empty() {
        safe = "unnamed".to_string();
    }
    format!("{directory}/{safe}.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_uses_first_line_and_caps_at_80() {
        assert_eq!(title("\n  改好了。  \n更多"), "改好了。");
        let long = "a".repeat(90);
        assert_eq!(title(&long).chars().count(), 80);
    }

    #[test]
    fn entries_merge_turns_and_skip_host_ids() {
        let turns = r#"[{
            "sessionId":"s1",
            "endedAt":100,
            "entries":[{"interval":1,"text":"a","final":false},{"interval":2,"text":"改好了。","final":true}]
        },{
            "sessionId":"s1",
            "endedAt":50,
            "entries":[{"interval":1,"text":"old","final":true}]
        },{
            "sessionId":"s2",
            "endedAt":100,
            "entries":[{"interval":1,"text":"x","final":true}]
        }]"#;
        let json = entries_json(turns, r#"["s2"]"#, 500).expect("entries");
        assert!(json.contains("\"sessionId\":\"s1\""));
        assert!(json.contains("改好了。"));
        assert!(!json.contains("\"s2\""));
    }

    #[test]
    fn merges_lists_and_builds_scoped_paths() {
        let host = r#"[{"sessionId":"h","updatedAt":1000,"running":false,"blank":false,"agentAvailable":true}]"#;
        let overlay = r#"[{"sessionId":"h","updatedAt":9999,"running":false,"blank":false,"agentAvailable":true},{"sessionId":"o","updatedAt":2000,"running":false,"blank":false,"agentAvailable":true}]"#;
        let merged = merged_list_json(host, overlay).expect("merged");
        assert!(!merged.contains("9999"));
        assert!(merged.contains("\"sessionId\":\"o\""));
        assert!(scoped_path("/d", "host", "scope").starts_with("/d/"));
        assert!(legacy_path("/d", "a/b").ends_with("/a_b.json"));
        assert!(legacy_path("/d", "").ends_with("/unnamed.json"));
    }
}
