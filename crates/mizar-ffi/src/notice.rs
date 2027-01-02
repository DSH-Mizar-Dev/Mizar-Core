//! Conversation notice classification from `ConversationNotice.swift`.

use mizar_protocol::{parse_json, JsonValue};

#[derive(uniffi::Enum, Clone, Debug, Eq, PartialEq)]
pub enum NoticeKind {
    Compacting,
    CompactionCancelled,
    Compacted,
    ModelChanged { model: String },
    EffortChanged { effort: String },
    ModelAndEffortChanged { model: String, effort: String },
    Other,
}

fn trim_ws(text: &str) -> &str {
    text.trim()
}

fn trim_quotes(text: &str) -> &str {
    text.trim_matches(|c| c == '"' || c == '\'' || c == '`')
}

pub(crate) fn clean_model_name(raw: &str) -> String {
    let mut text = trim_quotes(trim_ws(raw)).to_string();
    text = trim_ws(&text).to_string();
    while text.ends_with('.') || text.ends_with(',') {
        text.pop();
        text = trim_ws(&text).to_string();
    }
    let mut parts = text.splitn(2, '/');
    let first = parts.next().unwrap_or("");
    if let Some(rest) = parts.next() {
        let rest = trim_ws(rest);
        if !rest.is_empty() {
            return rest.to_string();
        }
    }
    let _ = first;
    text
}

pub(crate) fn normalized_effort(raw: &str) -> String {
    let mut text = trim_quotes(trim_ws(raw)).to_string();
    let lower = text.to_lowercase();
    if let Some(index) = lower.find("set to ") {
        let end = index + "set to ".len();
        if end <= text.len() && text.is_char_boundary(end) {
            text = text[end..].to_string();
        }
    } else if lower.starts_with("to ") {
        text = text[3..].to_string();
    } else if lower.starts_with(':') {
        text = text[1..].to_string();
    }
    text = trim_quotes(trim_ws(&text)).to_string();
    while text.ends_with('.') || text.ends_with(',') {
        text.pop();
    }
    text = trim_ws(&text).to_string();
    match text.to_lowercase().as_str() {
        "none" | "off" => "off".to_string(),
        "minimal" | "min" => "minimal".to_string(),
        "low" => "low".to_string(),
        "medium" | "med" => "medium".to_string(),
        "high" => "high".to_string(),
        "xhigh" | "x-high" | "max" => "max".to_string(),
        _ => text,
    }
}

pub(crate) fn classify(text: &str) -> NoticeKind {
    let trimmed = trim_ws(text);
    let lower = trimmed.to_lowercase();
    if let Some(tagged) = tagged(trimmed, &lower) {
        return tagged;
    }
    if let Some(compaction) = compaction(&lower) {
        return compaction;
    }
    if let Some(selection) = selection(trimmed, &lower) {
        return selection;
    }
    NoticeKind::Other
}

fn tagged(trimmed: &str, lower: &str) -> Option<NoticeKind> {
    if lower.starts_with("mizar:compaction-cancelled") {
        return Some(NoticeKind::CompactionCancelled);
    }
    if lower.starts_with("mizar:compacting") {
        return Some(NoticeKind::Compacting);
    }
    if lower.starts_with("mizar:compacted") {
        return Some(NoticeKind::Compacted);
    }
    if lower.starts_with("mizar:model-effort:") {
        let payload = trimmed.strip_prefix_len("mizar:model-effort:")?;
        let mut parts = payload.splitn(2, '|');
        let model = clean_model_name(parts.next().unwrap_or(""));
        if model.is_empty() {
            return Some(NoticeKind::Other);
        }
        let effort = normalized_effort(parts.next().unwrap_or(""));
        return Some(NoticeKind::ModelAndEffortChanged { model, effort });
    }
    if lower.starts_with("mizar:model:") {
        let payload = trimmed.strip_prefix_len("mizar:model:")?;
        let model = clean_model_name(payload);
        if model.is_empty() {
            return Some(NoticeKind::Other);
        }
        return Some(NoticeKind::ModelChanged { model });
    }
    if lower.starts_with("mizar:effort:") {
        let payload = trimmed.strip_prefix_len("mizar:effort:")?;
        let effort = normalized_effort(payload);
        if effort.is_empty() {
            return Some(NoticeKind::Other);
        }
        return Some(NoticeKind::EffortChanged { effort });
    }
    None
}

trait StripPrefixLen {
    fn strip_prefix_len(&self, prefix: &str) -> Option<&str>;
}

impl StripPrefixLen for str {
    fn strip_prefix_len(&self, prefix: &str) -> Option<&str> {
        if self.len() >= prefix.len()
            && self.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
        {
            Some(&self[prefix.len()..])
        } else {
            None
        }
    }
}

fn compaction(lower: &str) -> Option<NoticeKind> {
    if lower.contains("auto_compact_completed") {
        return Some(NoticeKind::Compacted);
    }
    if lower.contains("compaction cancelled")
        || lower.contains("compaction canceled")
        || lower.contains("compaction failed")
        || lower.contains("compaction error")
    {
        return Some(NoticeKind::CompactionCancelled);
    }
    if let Some(status) = token_after("compaction:", lower) {
        match status.as_str() {
            "failed" | "error" | "cancelled" | "canceled" => {
                return Some(NoticeKind::CompactionCancelled)
            }
            "running" | "pending" | "started" | "in_progress" => {
                return Some(NoticeKind::Compacting)
            }
            "completed" | "done" | "compaction" => return Some(NoticeKind::Compacted),
            _ => {}
        }
    }
    if lower.starts_with("compacting") || lower.contains(" compacting") {
        return Some(NoticeKind::Compacting);
    }
    if lower.contains("context compacted") {
        return Some(NoticeKind::Compacted);
    }
    if lower.contains("compacted") && lower.contains("history items") {
        return Some(NoticeKind::Compacted);
    }
    None
}

fn selection(trimmed: &str, lower: &str) -> Option<NoticeKind> {
    if lower.starts_with("model:") {
        let payload = trimmed.strip_prefix_len("model:")?;
        let model = model_payload(payload);
        if model.is_empty() {
            return None;
        }
        return Some(NoticeKind::ModelChanged { model });
    }
    if lower.contains("model switched to") || lower.contains("model changed to") {
        let marker = if lower.contains("model switched to") {
            "model switched to"
        } else {
            "model changed to"
        };
        let name = capture_after(marker, trimmed);
        let model = clean_model_name(&name);
        if model.is_empty() {
            return None;
        }
        return Some(NoticeKind::ModelChanged { model });
    }
    if lower.contains("model-selection")
        && (lower.contains("switched") || lower.contains("changed"))
    {
        if let Some(name) = last_quoted_or_trailing_token(trimmed) {
            let model = clean_model_name(&name);
            if !model.is_empty() {
                return Some(NoticeKind::ModelChanged { model });
            }
        }
    }
    if lower.contains("reasoning effort") {
        let effort = normalized_effort(&capture_after("reasoning effort", trimmed));
        if effort.is_empty() {
            return None;
        }
        return Some(NoticeKind::EffortChanged { effort });
    }
    None
}

fn model_payload(raw: &str) -> String {
    let trimmed = trim_ws(raw);
    if trimmed.starts_with('{') {
        if let Ok(JsonValue::Object(object)) = parse_json(trimmed) {
            for key in ["modelID", "modelId", "model"] {
                if let Some(JsonValue::String(model)) = object.get(key) {
                    if !model.is_empty() {
                        return clean_model_name(model);
                    }
                }
            }
        }
    }
    clean_model_name(trimmed)
}

fn token_after(marker: &str, lower: &str) -> Option<String> {
    let index = lower.find(marker)?;
    let rest = trim_ws(&lower[index + marker.len()..]);
    let first = rest
        .split([' ', ',', '.', ';'])
        .find(|part| !part.is_empty())?;
    Some(first.to_string())
}

fn capture_after(marker: &str, text: &str) -> String {
    let lower = text.to_lowercase();
    let Some(index) = lower.find(marker) else {
        return String::new();
    };
    let end = index + marker.len();
    if end <= text.len() && text.is_char_boundary(end) {
        trim_ws(&text[end..]).to_string()
    } else {
        trim_ws(&lower[end..]).to_string()
    }
}

fn last_quoted_or_trailing_token(text: &str) -> Option<String> {
    if let Some(end) = text.rfind('"') {
        if let Some(start) = text[..end].rfind('"') {
            let begin = start + 1;
            if begin < end {
                return Some(text[begin..end].to_string());
            }
        }
    }
    text.split(' ').next_back().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_tagged_and_sentence_notices() {
        assert_eq!(classify("mizar:compacting"), NoticeKind::Compacting);
        assert_eq!(classify("Compaction: running"), NoticeKind::Compacting);
        assert_eq!(classify("Context compacted"), NoticeKind::Compacted);
        assert_eq!(
            classify("mizar:model-effort:opencode-go/deepseek-v4|high"),
            NoticeKind::ModelAndEffortChanged {
                model: "deepseek-v4".into(),
                effort: "high".into()
            }
        );
        assert_eq!(
            classify("mizar:effort:xhigh"),
            NoticeKind::EffortChanged {
                effort: "max".into()
            }
        );
        assert_eq!(
            classify("model: {\"providerID\":\"x\",\"modelID\":\"deepseek-v4\"}"),
            NoticeKind::ModelChanged {
                model: "deepseek-v4".into()
            }
        );
        assert_eq!(
            classify("Model switched to \"claude-sonnet\""),
            NoticeKind::ModelChanged {
                model: "claude-sonnet".into()
            }
        );
        assert_eq!(classify("something else"), NoticeKind::Other);
    }

    #[test]
    fn cleans_names_and_efforts() {
        assert_eq!(
            clean_model_name("  \"opencode-go/deepseek-v4\" "),
            "deepseek-v4"
        );
        assert_eq!(normalized_effort(" max "), "max");
        assert_eq!(
            normalized_effort(
                "reasoning effort set to minimal".trim_start_matches("reasoning effort ")
            ),
            "minimal"
        );
    }
}
