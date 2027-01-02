//! Errors from reading or writing a 1.0.4 cache file.

use std::fmt;

use mizar_protocol::JsonError;

/// Why a cache file or value was rejected.
#[derive(Debug)]
pub enum StoreError {
    /// The text is not JSON, or an integer does not fit in `i64`.
    Json(JsonError),
    /// A field is missing, null, or a different JSON type.
    Field(&'static str),
    /// A number is not an exact integer this field can hold, or is non-finite.
    Number(&'static str),
    /// A value breaks a constraint the Swift decoder enforces.
    Invalid(&'static str),
    /// The filesystem rejected a read or write.
    Io(std::io::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(formatter, "{error}"),
            Self::Field(name) => {
                write!(formatter, "field {name} is missing or has the wrong type")
            }
            Self::Number(name) => write!(formatter, "field {name} is not an exact finite number"),
            Self::Invalid(name) => write!(formatter, "field {name} is not valid"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<JsonError> for StoreError {
    fn from(error: JsonError) -> Self {
        Self::Json(error)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
