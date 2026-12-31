//! State-frame wire codec bridge for `MizarKit`.
//!
//! Wire layout, validation, and error categories live in `mizar-protocol`.

use mizar_protocol::{Flags, FrameError, SessionState, StateFrame};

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

#[cfg(test)]
mod tests {
    use super::*;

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
