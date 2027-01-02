//! State-frame wire codec bridge for `MizarKit`.
//!
//! Wire layout, validation, and error categories live in `mizar-protocol`.

use std::sync::Mutex;

use mizar_protocol::{Applied, Flags, FrameError, SessionState, StateChannel, StateFrame};

use crate::FfiError;

/// One decoded state frame, without validating state tables in the shell.
#[derive(uniffi::Record, Clone, Debug, Eq, PartialEq)]
pub struct DecodedStateFrame {
    pub state_code: u8,
    pub flags: u8,
    pub interval: u32,
    pub text_seq: u32,
    pub text: String,
}

/// Decode result with a stable error kind for the Swift `StateFrameError`.
#[derive(uniffi::Enum, Clone, Debug, Eq, PartialEq)]
pub enum FrameDecodeResult {
    Frame(DecodedStateFrame),
    Failure { kind: String, code: u8 },
}

pub(crate) fn encode(
    state_code: u8,
    flags: u8,
    interval: u32,
    text_seq: u32,
    text: String,
) -> Result<Vec<u8>, ()> {
    let state = SessionState::from_code(state_code).ok_or(())?;
    let frame = StateFrame {
        state,
        interval,
        text_seq,
        flags: Flags::new(flags),
        text,
    };
    Ok(frame.encode())
}

pub(crate) fn decode(bytes: &[u8]) -> FrameDecodeResult {
    match StateFrame::decode(bytes) {
        Ok(frame) => FrameDecodeResult::Frame(DecodedStateFrame {
            state_code: frame.state.code(),
            flags: frame.flags.bits(),
            interval: frame.interval,
            text_seq: frame.text_seq,
            text: frame.text,
        }),
        Err(error) => {
            let (kind, code) = match error {
                FrameError::Truncated => ("truncated", 0),
                FrameError::NotAStateFrame => ("notAStateFrame", 0),
                FrameError::LengthMismatch => ("lengthMismatch", 0),
                FrameError::ContradictoryFlags => ("contradictoryFlags", 0),
                FrameError::UnknownState(code) => ("unknownState", code),
                FrameError::TextNotAllowed(code) => ("textNotAllowed", code),
                FrameError::NotUtf8 => ("notUTF8", 0),
            };
            FrameDecodeResult::Failure {
                kind: kind.to_string(),
                code,
            }
        }
    }
}

/// What the display does after a frame.
#[derive(uniffi::Enum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum StateAppliedKind {
    Began,
    Renewed,
    Updated,
    Finished,
    Stale,
}

/// The receiver state machine for one session's state channel.
#[derive(uniffi::Object)]
pub struct StateChannelCore {
    inner: Mutex<StateChannel>,
}

#[uniffi::export]
impl StateChannelCore {
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(StateChannel::new()),
        }
    }

    pub fn interval(&self) -> Option<u32> {
        lock(&self.inner).interval()
    }

    pub fn state_code(&self) -> Option<u8> {
        lock(&self.inner).state().map(SessionState::code)
    }

    pub fn text(&self) -> String {
        lock(&self.inner).text().to_string()
    }

    pub fn finished(&self) -> bool {
        lock(&self.inner).finished()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply(
        &self,
        state_code: u8,
        flags: u8,
        interval: u32,
        text_seq: u32,
        text: String,
        now_ms: i64,
    ) -> Result<StateAppliedKind, FfiError> {
        let state = SessionState::from_code(state_code).ok_or(FfiError::BadPayload)?;
        let frame = StateFrame {
            state,
            interval,
            text_seq,
            flags: Flags::new(flags),
            text,
        };
        let applied = lock(&self.inner).apply(&frame, now_ms);
        Ok(match applied {
            Applied::Began => StateAppliedKind::Began,
            Applied::Renewed => StateAppliedKind::Renewed,
            Applied::Updated => StateAppliedKind::Updated,
            Applied::Finished => StateAppliedKind::Finished,
            Applied::Stale => StateAppliedKind::Stale,
        })
    }

    pub fn is_stale(&self, now_ms: i64) -> bool {
        lock(&self.inner).is_stale(now_ms)
    }
}

impl Default for StateChannelCore {
    fn default() -> Self {
        Self::new()
    }
}

fn lock(mutex: &Mutex<StateChannel>) -> std::sync::MutexGuard<'_, StateChannel> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_follows_intervals_and_staleness() {
        let channel = StateChannelCore::new();
        assert_eq!(
            channel
                .apply(6, 0b0110, 1, 0, "第一段".into(), 1_000)
                .expect("applied"),
            StateAppliedKind::Began
        );
        assert_eq!(channel.text(), "第一段");
        assert_eq!(channel.state_code(), Some(6));
        assert_eq!(
            channel
                .apply(6, 0b0010, 1, 9, "第二段".into(), 2_000)
                .expect("applied"),
            StateAppliedKind::Updated
        );
        assert_eq!(channel.text(), "第一段第二段");
        assert_eq!(
            channel
                .apply(0, 0, 0, 0, String::new(), 2_000)
                .expect("applied"),
            StateAppliedKind::Stale
        );
        assert!(!channel.is_stale(14_000));
        assert!(channel.is_stale(15_000));
    }

    #[test]
    fn round_trips_a_text_frame() {
        let bytes = encode(6, 0b0110, 7, 9, "hello".into()).expect("encode");
        match decode(&bytes) {
            FrameDecodeResult::Frame(frame) => {
                assert_eq!(frame.state_code, 6);
                assert_eq!(frame.flags, 0b0110);
                assert_eq!(frame.interval, 7);
                assert_eq!(frame.text_seq, 9);
                assert_eq!(frame.text, "hello");
            }
            _ => panic!("expected frame"),
        }
        match decode(&[0x53, 1]) {
            FrameDecodeResult::Failure { kind, .. } => assert_eq!(kind, "truncated"),
            _ => panic!("expected failure"),
        }
    }
}
