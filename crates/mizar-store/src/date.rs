//! `JSONEncoder`'s default `Date` strategy.
//!
//! `Date.encode` writes `timeIntervalSinceReferenceDate`: seconds since
//! 2001-01-01 00:00:00 UTC, as a JSON number. A whole number of seconds is a
//! digit string (`-978307200`), not `seconds.0`. Unix epoch is `-978307200`.

use mizar_protocol::JsonValue;

use crate::error::StoreError;
use crate::jsonext::number_value;

/// Seconds since 2001-01-01 00:00:00 UTC.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwiftDate {
    /// `Date.timeIntervalSinceReferenceDate`.
    pub reference_seconds: f64,
}

impl SwiftDate {
    /// Seconds from 1970-01-01 UTC to the Swift reference date.
    pub const REFERENCE_UNIX_OFFSET: f64 = 978_307_200.0;

    /// Build a date from Swift's reference interval. Non-finite values are rejected.
    pub fn from_reference_seconds(seconds: f64) -> Result<Self, StoreError> {
        if !seconds.is_finite() {
            return Err(StoreError::Number("date"));
        }
        Ok(Self {
            reference_seconds: seconds,
        })
    }

    /// Build a date from seconds since the Unix epoch.
    pub fn from_unix_seconds(seconds: f64) -> Result<Self, StoreError> {
        Self::from_reference_seconds(seconds - Self::REFERENCE_UNIX_OFFSET)
    }

    /// Seconds since the Unix epoch.
    pub fn unix_seconds(self) -> f64 {
        self.reference_seconds + Self::REFERENCE_UNIX_OFFSET
    }

    pub(crate) fn to_json(self, field: &'static str) -> Result<JsonValue, StoreError> {
        number_value(self.reference_seconds, field)
    }

    pub(crate) fn from_json(value: &JsonValue, field: &'static str) -> Result<Self, StoreError> {
        let seconds = match value {
            JsonValue::Integer(integer) => {
                let widened = *integer as f64;
                if widened as i64 != *integer {
                    return Err(StoreError::Number(field));
                }
                widened
            }
            JsonValue::Number(number) if number.is_finite() => *number,
            JsonValue::Number(_) => return Err(StoreError::Number(field)),
            _ => return Err(StoreError::Field(field)),
        };
        Self::from_reference_seconds(seconds)
    }
}
