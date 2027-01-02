//! JSON values that keep integers as `i64`.
//!
//! OpenCode `seq` is `epoch_ms * 1_000_000 + rank`, about `1.8e18`. A parser that
//! visits `f64` first cannot tell two records in the same millisecond apart.
//! `true` is still a boolean, never `1`. A fractional literal stays a float even
//! when it is a whole number (`1.0`); equality treats that float as the same
//! value as the integer it names exactly.

use std::collections::BTreeMap;
use std::fmt;

use crate::JsonError;

/// One JSON value.
#[derive(Debug, Clone)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Integer(i64),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl PartialEq for JsonValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(left), Self::Bool(right)) => left == right,
            (Self::Integer(left), Self::Integer(right)) => left == right,
            (Self::Number(left), Self::Number(right)) => left == right,
            (Self::Integer(integer), Self::Number(number))
            | (Self::Number(number), Self::Integer(integer)) => {
                number_is_exact_i64(*number, *integer)
            }
            (Self::String(left), Self::String(right)) => left == right,
            (Self::Array(left), Self::Array(right)) => left == right,
            (Self::Object(left), Self::Object(right)) => left == right,
            _ => false,
        }
    }
}

fn number_is_exact_i64(number: f64, integer: i64) -> bool {
    number.is_finite() && number.round() == number && i64_from_exact_f64(number) == Some(integer)
}

fn i64_from_exact_f64(number: f64) -> Option<i64> {
    if !number.is_finite() || number.round() != number {
        return None;
    }
    if number < i64::MIN as f64 || number > i64::MAX as f64 {
        return None;
    }
    let integer = number as i64;
    if integer as f64 == number {
        Some(integer)
    } else {
        None
    }
}

impl JsonValue {
    /// The value as a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    /// The value as a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// Widen an integer to `f64`. Values above `2^53` lose precision.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Integer(value) => Some(*value as f64),
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    /// An integer, or a finite float that is an exact integer `i64` can hold.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(value) => Some(*value),
            Self::Number(value) => i64_from_exact_f64(*value),
            _ => None,
        }
    }

    /// Object member. Missing keys and non-objects are both `None`.
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self {
            Self::Object(members) => members.get(key),
            _ => None,
        }
    }

    /// Array index.
    pub fn get_index(&self, index: usize) -> Option<&JsonValue> {
        match self {
            Self::Array(items) => items.get(index),
            _ => None,
        }
    }

    /// Encode this value. Integers are decimal digits, never an exponent.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_json(&mut out, self);
        out
    }
}

impl fmt::Display for JsonValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_json())
    }
}

/// Parse one JSON value. Trailing non-whitespace is an error.
pub fn parse_json(input: &str) -> Result<JsonValue, JsonError> {
    let mut parser = Parser {
        bytes: input.as_bytes(),
        index: 0,
        depth: 0,
    };
    parser.skip_ws();
    if parser.eof() {
        return Err(JsonError::Empty);
    }
    let value = parser.parse_value()?;
    parser.skip_ws();
    if !parser.eof() {
        return Err(JsonError::Trailing);
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    index: usize,
    depth: u32,
}

impl<'a> Parser<'a> {
    fn eof(&self) -> bool {
        self.index >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.index).copied()
    }

    fn bump(&mut self) -> Result<u8, JsonError> {
        let byte = self.peek().ok_or(JsonError::Truncated)?;
        self.index += 1;
        Ok(byte)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.index += 1;
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, JsonError> {
        self.skip_ws();
        match self.peek().ok_or(JsonError::Truncated)? {
            b'n' => self.keyword(b"null", JsonValue::Null),
            b't' => self.keyword(b"true", JsonValue::Bool(true)),
            b'f' => self.keyword(b"false", JsonValue::Bool(false)),
            b'"' => Ok(JsonValue::String(self.parse_string()?)),
            b'[' => self.parse_array(),
            b'{' => self.parse_object(),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(JsonError::Invalid),
        }
    }

    fn keyword(&mut self, literal: &[u8], value: JsonValue) -> Result<JsonValue, JsonError> {
        for expected in literal {
            if self.bump()? != *expected {
                return Err(JsonError::Invalid);
            }
        }
        Ok(value)
    }

    fn enter(&mut self) -> Result<(), JsonError> {
        self.depth += 1;
        if self.depth > 64 {
            return Err(JsonError::TooDeep);
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.depth -= 1;
    }

    fn parse_array(&mut self) -> Result<JsonValue, JsonError> {
        self.bump()?;
        self.enter()?;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b']') {
                self.bump()?;
                self.leave();
                return Ok(JsonValue::Array(items));
            }
            if !items.is_empty() {
                if self.bump()? != b',' {
                    return Err(JsonError::Invalid);
                }
                self.skip_ws();
                if self.peek() == Some(b']') {
                    return Err(JsonError::Invalid);
                }
            }
            items.push(self.parse_value()?);
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, JsonError> {
        self.bump()?;
        self.enter()?;
        let mut members = BTreeMap::new();
        loop {
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.bump()?;
                self.leave();
                return Ok(JsonValue::Object(members));
            }
            if !members.is_empty() {
                if self.bump()? != b',' {
                    return Err(JsonError::Invalid);
                }
                self.skip_ws();
                if self.peek() == Some(b'}') {
                    return Err(JsonError::Invalid);
                }
            }
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(JsonError::Invalid);
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.bump()? != b':' {
                return Err(JsonError::Invalid);
            }
            let value = self.parse_value()?;
            members.insert(key, value);
        }
    }

    fn parse_string(&mut self) -> Result<String, JsonError> {
        if self.bump()? != b'"' {
            return Err(JsonError::Invalid);
        }
        let mut out = Vec::new();
        loop {
            match self.bump()? {
                b'"' => return String::from_utf8(out).map_err(|_| JsonError::Invalid),
                b'\\' => {
                    let escaped = match self.bump()? {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{0008}',
                        b'f' => '\u{000c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.parse_unicode_escape()?,
                        _ => return Err(JsonError::Invalid),
                    };
                    let mut encoded = [0u8; 4];
                    out.extend_from_slice(escaped.encode_utf8(&mut encoded).as_bytes());
                }
                byte if byte < 0x20 => return Err(JsonError::Invalid),
                byte => out.push(byte),
            }
        }
    }

    fn parse_unicode_escape(&mut self) -> Result<char, JsonError> {
        let unit = self.parse_hex4()?;
        if (0xD800..=0xDBFF).contains(&unit) {
            if self.bump()? != b'\\' || self.bump()? != b'u' {
                return Err(JsonError::Invalid);
            }
            let low = self.parse_hex4()?;
            if !(0xDC00..=0xDFFF).contains(&low) {
                return Err(JsonError::Invalid);
            }
            let code = 0x10000 + (((unit as u32) - 0xD800) << 10) + ((low as u32) - 0xDC00);
            return char::from_u32(code).ok_or(JsonError::Invalid);
        }
        if (0xDC00..=0xDFFF).contains(&unit) {
            return Err(JsonError::Invalid);
        }
        char::from_u32(unit as u32).ok_or(JsonError::Invalid)
    }

    fn parse_hex4(&mut self) -> Result<u16, JsonError> {
        let mut value = 0u16;
        for _ in 0..4 {
            let byte = self.bump()?;
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return Err(JsonError::Invalid),
            };
            value = (value << 4) | u16::from(digit);
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<JsonValue, JsonError> {
        let start = self.index;
        if self.peek() == Some(b'-') {
            self.index += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.index += 1;
                if self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    return Err(JsonError::Invalid);
                }
            }
            Some(b'1'..=b'9') => {
                self.index += 1;
                while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    self.index += 1;
                }
            }
            _ => return Err(JsonError::Invalid),
        }
        let mut real = false;
        if self.peek() == Some(b'.') {
            real = true;
            self.index += 1;
            let fraction = self.index;
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.index += 1;
            }
            if self.index == fraction {
                return Err(JsonError::Invalid);
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            real = true;
            self.index += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.index += 1;
            }
            let exponent = self.index;
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.index += 1;
            }
            if self.index == exponent {
                return Err(JsonError::Invalid);
            }
        }
        let text =
            std::str::from_utf8(&self.bytes[start..self.index]).map_err(|_| JsonError::Invalid)?;
        if !real {
            return text
                .parse::<i64>()
                .map(JsonValue::Integer)
                .map_err(|_| JsonError::IntegerOutOfRange);
        }
        let number: f64 = text.parse().map_err(|_| JsonError::Invalid)?;
        if !number.is_finite() {
            return Err(JsonError::Invalid);
        }
        Ok(JsonValue::Number(number))
    }
}

fn write_json(out: &mut String, value: &JsonValue) {
    match value {
        JsonValue::Null => out.push_str("null"),
        JsonValue::Bool(true) => out.push_str("true"),
        JsonValue::Bool(false) => out.push_str("false"),
        JsonValue::Integer(value) => out.push_str(&value.to_string()),
        JsonValue::Number(value) => {
            let rendered = format!("{value}");
            if !rendered.contains(['.', 'e', 'E']) {
                out.push_str(&rendered);
                out.push_str(".0");
            } else {
                out.push_str(&rendered);
            }
        }
        JsonValue::String(value) => write_string(out, value),
        JsonValue::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(out, item);
            }
            out.push(']');
        }
        JsonValue::Object(members) => {
            out.push('{');
            for (index, (key, item)) in members.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(out, key);
                out.push(':');
                write_json(out, item);
            }
            out.push('}');
        }
    }
}

fn write_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_above_2_pow_53_round_trips_and_bool_stays_bool() {
        let exact: i64 = 1_798_025_100_803_000_001;
        let decoded = parse_json(
            r#"{"seq":1798025100803000001,"ok":true,"half":1.5,"n":42,"items":[1798025100803000001]}"#,
        )
        .unwrap();
        assert_eq!(decoded.get("seq").and_then(JsonValue::as_i64), Some(exact));
        assert_eq!(decoded.get("ok").and_then(JsonValue::as_bool), Some(true));
        assert_eq!(decoded.get("half").and_then(JsonValue::as_f64), Some(1.5));
        assert_eq!(decoded.get("half").and_then(JsonValue::as_i64), None);
        assert_eq!(decoded.get("n"), Some(&JsonValue::Integer(42)));
        assert_eq!(decoded.get("n"), Some(&JsonValue::Number(42.0)));
        assert_eq!(JsonValue::Number(42.0), JsonValue::Integer(42));
        let rounded = exact as f64;
        assert_ne!(JsonValue::Integer(exact), JsonValue::Number(rounded));
        let encoded = decoded.get("seq").unwrap().to_json();
        assert!(encoded.contains(&exact.to_string()));
        assert_eq!(parse_json(&encoded).unwrap(), JsonValue::Integer(exact));
        assert_eq!(JsonValue::Number(3.0).as_i64(), Some(3));
        assert_eq!(JsonValue::Number(3.5).as_i64(), None);
    }

    #[test]
    fn neighboring_opencode_seqs_stay_distinct() {
        let turn3_start: i64 = 1_798_016_797_914_000_000;
        let turn3_user: i64 = 1_798_016_797_914_000_001;
        let decoded =
            parse_json(r#"[{"seq":1798016797914000000},{"seq":1798016797914000001}]"#).unwrap();
        assert_eq!(
            decoded.get_index(0).unwrap().get("seq").unwrap().as_i64(),
            Some(turn3_start)
        );
        assert_eq!(
            decoded.get_index(1).unwrap().get("seq").unwrap().as_i64(),
            Some(turn3_user)
        );
        assert_ne!(turn3_start, turn3_user);
    }

    #[test]
    fn string_escapes_and_surrogate_pair() {
        let decoded = parse_json(r#""\uD83C\uDF1F line\n""#).unwrap();
        assert_eq!(decoded.as_str(), Some("🌟 line\n"));
        let encoded = decoded.to_json();
        assert_eq!(parse_json(&encoded).unwrap(), decoded);
    }

    #[test]
    fn large_multibyte_string_parses_and_validates_once() {
        let unit = "héllo🌟";
        let count = 20_000;
        let expected = unit.repeat(count);
        let text = format!("\"{expected}\\n\"");
        let parsed = parse_json(&text).unwrap();
        assert_eq!(parsed.as_str(), Some(format!("{expected}\n").as_str()));
        assert!(parsed.as_str().unwrap().starts_with(unit));
        // A raw control byte inside a long string is still rejected.
        let bad = format!("\"{}\u{0001}\"", "a".repeat(100_000));
        assert_eq!(parse_json(&bad), Err(JsonError::Invalid));
        // A truncated long string is truncated, not invalid.
        let truncated = format!("\"{}", "é".repeat(100_000));
        assert_eq!(parse_json(&truncated), Err(JsonError::Truncated));
    }

    #[test]
    fn rejects_trailing_junk_and_leading_zero() {
        assert_eq!(parse_json("1 2"), Err(JsonError::Trailing));
        assert_eq!(parse_json("01"), Err(JsonError::Invalid));
        assert_eq!(parse_json(""), Err(JsonError::Empty));
        assert_eq!(
            parse_json("9223372036854775808"),
            Err(JsonError::IntegerOutOfRange)
        );
    }
}
