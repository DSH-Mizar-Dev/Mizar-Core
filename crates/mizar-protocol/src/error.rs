//! Errors from the phone wire codecs.

use std::fmt;

/// Why JSON text was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonError {
    /// No value was present.
    Empty,
    /// The text ended inside a value.
    Truncated,
    /// The text is not JSON.
    Invalid,
    /// A complete value was followed by more non-whitespace.
    Trailing,
    /// Arrays or objects nested past the codec limit.
    TooDeep,
    /// A digit-only number does not fit in `i64`. It is not rounded through `f64`.
    IntegerOutOfRange,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "empty JSON"),
            Self::Truncated => write!(f, "truncated JSON"),
            Self::Invalid => write!(f, "invalid JSON"),
            Self::Trailing => write!(f, "trailing JSON"),
            Self::TooDeep => write!(f, "JSON nested too deeply"),
            Self::IntegerOutOfRange => write!(f, "JSON integer does not fit in i64"),
        }
    }
}

impl std::error::Error for JsonError {}

/// Why a state-channel buffer was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// Shorter than the 13-byte header.
    Truncated,
    /// Does not start with `0x53`.
    NotAStateFrame,
    /// The declared payload length and the buffer length disagree.
    LengthMismatch,
    /// A heartbeat carrying text, or text without the append flag.
    ContradictoryFlags,
    /// The state code is not one this build knows.
    UnknownState(u8),
    /// Body text on a state that cannot carry any.
    TextNotAllowed(u8),
    /// Body text is not UTF-8.
    NotUtf8,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "frame shorter than its header"),
            Self::NotAStateFrame => write!(f, "not a state frame"),
            Self::LengthMismatch => write!(f, "declared payload length is wrong"),
            Self::ContradictoryFlags => write!(f, "flags contradict the payload"),
            Self::UnknownState(code) => write!(f, "unknown state code {code}"),
            Self::TextNotAllowed(code) => write!(f, "state {code} carries no text"),
            Self::NotUtf8 => write!(f, "text payload is not UTF-8"),
        }
    }
}

impl std::error::Error for FrameError {}
