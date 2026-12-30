//! Field reads over `mizar_protocol::JsonValue`.
//!
//! Integers stay on the `Integer` arm. A fractional literal is not accepted as
//! an `i64` unless it is an exact whole number (`1.0`). Seq fields must use the
//! `i64` readers; `f64` readers are only for Swift `Double`.

use std::collections::BTreeMap;

use mizar_protocol::{parse_json, JsonValue};

use crate::date::SwiftDate;
use crate::error::StoreError;

pub(crate) fn parse_root(text: &str) -> Result<JsonValue, StoreError> {
    parse_json(text).map_err(StoreError::Json)
}

pub(crate) fn expect_object<'a>(
    value: &'a JsonValue,
    field: &'static str,
) -> Result<&'a BTreeMap<String, JsonValue>, StoreError> {
    match value {
        JsonValue::Object(map) => Ok(map),
        _ => Err(StoreError::Field(field)),
    }
}

pub(crate) fn render(value: Result<JsonValue, StoreError>) -> Result<String, StoreError> {
    Ok(value?.to_json())
}

/// A JSON number the way Swift writes `Double` and `Date`: a whole value is digits.
pub(crate) fn number_value(value: f64, field: &'static str) -> Result<JsonValue, StoreError> {
    if !value.is_finite() {
        return Err(StoreError::Number(field));
    }
    if value == 0.0 {
        return Ok(JsonValue::Integer(0));
    }
    // `i64::MAX` is not an exact `f64`. Stay strictly below `2^63` so the cast
    // cannot saturate to a different integer.
    let max_exact = (1u64 << 63) as f64;
    if value.fract() == 0.0 && value >= i64::MIN as f64 && value < max_exact {
        let integer = value as i64;
        if integer as f64 == value {
            return Ok(JsonValue::Integer(integer));
        }
    }
    Ok(JsonValue::Number(value))
}

pub(crate) fn json_str(value: &str) -> JsonValue {
    JsonValue::String(value.to_string())
}

pub(crate) fn json_i64(value: i64) -> JsonValue {
    JsonValue::Integer(value)
}

pub(crate) fn json_bool(value: bool) -> JsonValue {
    JsonValue::Bool(value)
}

pub(crate) struct ObjectBuilder {
    map: BTreeMap<String, JsonValue>,
}

impl ObjectBuilder {
    pub(crate) fn new() -> Self {
        Self {
            map: BTreeMap::new(),
        }
    }

    pub(crate) fn field(&mut self, key: &str, value: JsonValue) {
        self.map.insert(key.to_string(), value);
    }

    pub(crate) fn optional(&mut self, key: &str, value: Option<JsonValue>) {
        if let Some(value) = value {
            self.field(key, value);
        }
    }

    pub(crate) fn finish(self) -> JsonValue {
        JsonValue::Object(self.map)
    }
}

fn present<'a>(
    map: &'a BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<&'a JsonValue, StoreError> {
    match map.get(key) {
        Some(JsonValue::Null) | None => Err(StoreError::Field(key)),
        Some(value) => Ok(value),
    }
}

pub(crate) fn req_str(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<String, StoreError> {
    match present(map, key)? {
        JsonValue::String(value) => Ok(value.clone()),
        _ => Err(StoreError::Field(key)),
    }
}

pub(crate) fn opt_str(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<String>, StoreError> {
    match map.get(key) {
        Some(JsonValue::Null) | None => Ok(None),
        Some(JsonValue::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(StoreError::Field(key)),
    }
}

pub(crate) fn req_bool(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<bool, StoreError> {
    match present(map, key)? {
        JsonValue::Bool(value) => Ok(*value),
        _ => Err(StoreError::Field(key)),
    }
}

pub(crate) fn opt_bool(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<bool>, StoreError> {
    match map.get(key) {
        Some(JsonValue::Null) | None => Ok(None),
        Some(JsonValue::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(StoreError::Field(key)),
    }
}

pub(crate) fn bool_or(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
    default: bool,
) -> Result<bool, StoreError> {
    Ok(opt_bool(map, key)?.unwrap_or(default))
}

pub(crate) fn req_i64(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<i64, StoreError> {
    match present(map, key)? {
        JsonValue::Integer(value) => Ok(*value),
        JsonValue::Number(value) => JsonValue::Number(*value)
            .as_i64()
            .ok_or(StoreError::Number(key)),
        _ => Err(StoreError::Field(key)),
    }
}

pub(crate) fn opt_i64(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<i64>, StoreError> {
    match map.get(key) {
        Some(JsonValue::Null) | None => Ok(None),
        Some(JsonValue::Integer(value)) => Ok(Some(*value)),
        Some(JsonValue::Number(value)) => JsonValue::Number(*value)
            .as_i64()
            .map(Some)
            .ok_or(StoreError::Number(key)),
        Some(_) => Err(StoreError::Field(key)),
    }
}

pub(crate) fn i64_or(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
    default: i64,
) -> Result<i64, StoreError> {
    Ok(opt_i64(map, key)?.unwrap_or(default))
}

pub(crate) fn req_u32(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<u32, StoreError> {
    u32::try_from(req_i64(map, key)?).map_err(|_| StoreError::Number(key))
}

pub(crate) fn u32_or(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
    default: u32,
) -> Result<u32, StoreError> {
    match opt_i64(map, key)? {
        None => Ok(default),
        Some(value) => u32::try_from(value).map_err(|_| StoreError::Number(key)),
    }
}

pub(crate) fn req_u8(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<u8, StoreError> {
    u8::try_from(req_i64(map, key)?).map_err(|_| StoreError::Number(key))
}

pub(crate) fn req_f64(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<f64, StoreError> {
    match present(map, key)? {
        JsonValue::Integer(value) => Ok(*value as f64),
        JsonValue::Number(value) if value.is_finite() => Ok(*value),
        JsonValue::Number(_) => Err(StoreError::Number(key)),
        _ => Err(StoreError::Field(key)),
    }
}

pub(crate) fn opt_f64(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<f64>, StoreError> {
    match map.get(key) {
        Some(JsonValue::Null) | None => Ok(None),
        Some(JsonValue::Integer(value)) => Ok(Some(*value as f64)),
        Some(JsonValue::Number(value)) if value.is_finite() => Ok(Some(*value)),
        Some(JsonValue::Number(_)) => Err(StoreError::Number(key)),
        Some(_) => Err(StoreError::Field(key)),
    }
}

pub(crate) fn req_date(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<SwiftDate, StoreError> {
    SwiftDate::from_json(present(map, key)?, key)
}

pub(crate) fn opt_date(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<SwiftDate>, StoreError> {
    match map.get(key) {
        Some(JsonValue::Null) | None => Ok(None),
        Some(value) => SwiftDate::from_json(value, key).map(Some),
    }
}

pub(crate) fn req_array<'a>(
    map: &'a BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<&'a [JsonValue], StoreError> {
    match present(map, key)? {
        JsonValue::Array(items) => Ok(items),
        _ => Err(StoreError::Field(key)),
    }
}

pub(crate) fn opt_array<'a>(
    map: &'a BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<&'a [JsonValue]>, StoreError> {
    match map.get(key) {
        Some(JsonValue::Null) | None => Ok(None),
        Some(JsonValue::Array(items)) => Ok(Some(items)),
        Some(_) => Err(StoreError::Field(key)),
    }
}

pub(crate) fn opt_object<'a>(
    map: &'a BTreeMap<String, JsonValue>,
    key: &'static str,
) -> Result<Option<&'a BTreeMap<String, JsonValue>>, StoreError> {
    match map.get(key) {
        Some(JsonValue::Null) | None => Ok(None),
        Some(JsonValue::Object(object)) => Ok(Some(object)),
        Some(_) => Err(StoreError::Field(key)),
    }
}

pub(crate) fn string_or(
    map: &BTreeMap<String, JsonValue>,
    key: &'static str,
    default: &str,
) -> Result<String, StoreError> {
    match map.get(key) {
        Some(JsonValue::Null) | None => Ok(default.to_string()),
        Some(JsonValue::String(value)) => Ok(value.clone()),
        Some(_) => Err(StoreError::Field(key)),
    }
}

pub(crate) fn decode_array<T>(
    items: &[JsonValue],
    decode: impl Fn(&JsonValue) -> Result<T, StoreError>,
) -> Result<Vec<T>, StoreError> {
    items.iter().map(decode).collect()
}
