//! `SessionStatsFrame` and the nested usage objects stored on a conversation.

use mizar_protocol::JsonValue;

use crate::error::StoreError;
use crate::jsonext::{
    expect_object, json_i64, json_str, number_value, opt_f64, opt_i64, opt_object, opt_str,
    req_f64, req_i64, req_str, ObjectBuilder,
};

/// The last usage frame stored beside a conversation. Every member is optional.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionStatsFrame {
    pub token_usage: Option<TokenUsage>,
    pub cache_hit: Option<CacheHit>,
    pub context: Option<ContextPressure>,
    pub stats: Option<Throughput>,
    pub model: Option<ModelSelectionPair>,
    pub permission_preset: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TokenUsage {
    pub uncached_input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub billed_input_tokens: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CacheHit {
    pub ratio: Option<f64>,
    pub display_percent: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextPressure {
    pub window: Option<i64>,
    pub pressure_tokens: Option<i64>,
    pub projected_tokens: Option<i64>,
    pub percent: Option<i64>,
    pub breakdown: Option<ContextBreakdown>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContextBreakdown {
    pub system_tokens: i64,
    pub tools_tokens: i64,
    pub message_tokens: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Throughput {
    pub turns: i64,
    pub steps: i64,
    pub llm_ms: f64,
    pub tool_ms: f64,
    pub ttft_ms: Option<f64>,
    pub decode_tokens_per_second: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelSelectionPair {
    pub last_used: Option<ModelSelection>,
    pub next: Option<ModelSelection>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelSelection {
    pub provider: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
}

pub(crate) fn decode_stats(value: &JsonValue) -> Result<SessionStatsFrame, StoreError> {
    let map = expect_object(value, "stats")?;
    Ok(SessionStatsFrame {
        token_usage: match opt_object(map, "tokenUsage")? {
            Some(object) => Some(decode_token_usage(object)?),
            None => None,
        },
        cache_hit: match opt_object(map, "cacheHit")? {
            Some(object) => Some(decode_cache_hit(object)?),
            None => None,
        },
        context: match opt_object(map, "context")? {
            Some(object) => Some(decode_context(object)?),
            None => None,
        },
        stats: match opt_object(map, "stats")? {
            Some(object) => Some(decode_throughput(object)?),
            None => None,
        },
        model: match opt_object(map, "model")? {
            Some(object) => Some(decode_pair(object)?),
            None => None,
        },
        permission_preset: opt_str(map, "permissionPreset")?,
        title: opt_str(map, "title")?,
    })
}

fn decode_token_usage(
    map: &std::collections::BTreeMap<String, JsonValue>,
) -> Result<TokenUsage, StoreError> {
    Ok(TokenUsage {
        uncached_input_tokens: req_i64(map, "uncachedInputTokens")?,
        output_tokens: req_i64(map, "outputTokens")?,
        cache_read_tokens: req_i64(map, "cacheReadTokens")?,
        cache_write_tokens: req_i64(map, "cacheWriteTokens")?,
        billed_input_tokens: req_i64(map, "billedInputTokens")?,
    })
}

fn decode_cache_hit(
    map: &std::collections::BTreeMap<String, JsonValue>,
) -> Result<CacheHit, StoreError> {
    Ok(CacheHit {
        ratio: opt_f64(map, "ratio")?,
        display_percent: opt_str(map, "displayPercent")?,
    })
}

fn decode_context(
    map: &std::collections::BTreeMap<String, JsonValue>,
) -> Result<ContextPressure, StoreError> {
    Ok(ContextPressure {
        window: opt_i64(map, "window")?,
        pressure_tokens: opt_i64(map, "pressureTokens")?,
        projected_tokens: opt_i64(map, "projectedTokens")?,
        percent: opt_i64(map, "percent")?,
        breakdown: match opt_object(map, "breakdown")? {
            Some(object) => Some(ContextBreakdown {
                system_tokens: req_i64(object, "systemTokens")?,
                tools_tokens: req_i64(object, "toolsTokens")?,
                message_tokens: req_i64(object, "messageTokens")?,
            }),
            None => None,
        },
    })
}

fn decode_throughput(
    map: &std::collections::BTreeMap<String, JsonValue>,
) -> Result<Throughput, StoreError> {
    Ok(Throughput {
        turns: req_i64(map, "turns")?,
        steps: req_i64(map, "steps")?,
        llm_ms: req_f64(map, "llmMs")?,
        tool_ms: req_f64(map, "toolMs")?,
        ttft_ms: opt_f64(map, "ttftMs")?,
        decode_tokens_per_second: opt_f64(map, "decodeTokensPerSecond")?,
    })
}

fn decode_pair(
    map: &std::collections::BTreeMap<String, JsonValue>,
) -> Result<ModelSelectionPair, StoreError> {
    Ok(ModelSelectionPair {
        last_used: match opt_object(map, "lastUsed")? {
            Some(object) => Some(decode_selection(object)?),
            None => None,
        },
        next: match opt_object(map, "next")? {
            Some(object) => Some(decode_selection(object)?),
            None => None,
        },
    })
}

fn decode_selection(
    map: &std::collections::BTreeMap<String, JsonValue>,
) -> Result<ModelSelection, StoreError> {
    Ok(ModelSelection {
        provider: req_str(map, "provider")?,
        model: req_str(map, "model")?,
        reasoning_effort: opt_str(map, "reasoningEffort")?,
    })
}

pub(crate) fn encode_stats(frame: &SessionStatsFrame) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    if let Some(usage) = &frame.token_usage {
        object.field("tokenUsage", encode_token_usage(usage));
    }
    if let Some(hit) = &frame.cache_hit {
        object.field("cacheHit", encode_cache_hit(hit)?);
    }
    if let Some(context) = &frame.context {
        object.field("context", encode_context(context)?);
    }
    if let Some(stats) = &frame.stats {
        object.field("stats", encode_throughput(stats)?);
    }
    if let Some(model) = &frame.model {
        object.field("model", encode_pair(model)?);
    }
    object.optional(
        "permissionPreset",
        frame.permission_preset.as_deref().map(json_str),
    );
    object.optional("title", frame.title.as_deref().map(json_str));
    Ok(object.finish())
}

fn encode_token_usage(usage: &TokenUsage) -> JsonValue {
    let mut object = ObjectBuilder::new();
    object.field("uncachedInputTokens", json_i64(usage.uncached_input_tokens));
    object.field("outputTokens", json_i64(usage.output_tokens));
    object.field("cacheReadTokens", json_i64(usage.cache_read_tokens));
    object.field("cacheWriteTokens", json_i64(usage.cache_write_tokens));
    object.field("billedInputTokens", json_i64(usage.billed_input_tokens));
    object.finish()
}

fn encode_cache_hit(hit: &CacheHit) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    if let Some(ratio) = hit.ratio {
        object.field("ratio", number_value(ratio, "ratio")?);
    }
    object.optional(
        "displayPercent",
        hit.display_percent.as_deref().map(json_str),
    );
    Ok(object.finish())
}

fn encode_context(context: &ContextPressure) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.optional("window", context.window.map(json_i64));
    object.optional("pressureTokens", context.pressure_tokens.map(json_i64));
    object.optional("projectedTokens", context.projected_tokens.map(json_i64));
    object.optional("percent", context.percent.map(json_i64));
    if let Some(breakdown) = &context.breakdown {
        let mut nested = ObjectBuilder::new();
        nested.field("systemTokens", json_i64(breakdown.system_tokens));
        nested.field("toolsTokens", json_i64(breakdown.tools_tokens));
        nested.field("messageTokens", json_i64(breakdown.message_tokens));
        object.field("breakdown", nested.finish());
    }
    Ok(object.finish())
}

fn encode_throughput(stats: &Throughput) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    object.field("turns", json_i64(stats.turns));
    object.field("steps", json_i64(stats.steps));
    object.field("llmMs", number_value(stats.llm_ms, "llmMs")?);
    object.field("toolMs", number_value(stats.tool_ms, "toolMs")?);
    if let Some(ttft) = stats.ttft_ms {
        object.field("ttftMs", number_value(ttft, "ttftMs")?);
    }
    if let Some(rate) = stats.decode_tokens_per_second {
        object.field(
            "decodeTokensPerSecond",
            number_value(rate, "decodeTokensPerSecond")?,
        );
    }
    Ok(object.finish())
}

fn encode_pair(pair: &ModelSelectionPair) -> Result<JsonValue, StoreError> {
    let mut object = ObjectBuilder::new();
    if let Some(selection) = &pair.last_used {
        object.field("lastUsed", encode_selection(selection));
    }
    if let Some(selection) = &pair.next {
        object.field("next", encode_selection(selection));
    }
    Ok(object.finish())
}

fn encode_selection(selection: &ModelSelection) -> JsonValue {
    let mut object = ObjectBuilder::new();
    object.field("provider", json_str(&selection.provider));
    object.field("model", json_str(&selection.model));
    object.optional(
        "reasoningEffort",
        selection.reasoning_effort.as_deref().map(json_str),
    );
    object.finish()
}
