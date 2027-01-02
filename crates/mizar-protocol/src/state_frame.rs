//! The 13-byte state channel.
//!
//! Byte layout matches the desktop host and the iOS 1.0.4 phone codec, and the
//! golden frames in `fixtures/state-frames.json`. Apply rules follow the phone:
//! a same-interval frame that is not a heartbeat, and not final, is `Updated`
//! even when it carries no text flag. A gap in an append does not splice text;
//! the receiver waits for the next snapshot. `last_at` still moves before that
//! gap is noticed, matching `StateChannel.apply` in `SessionStateFrameCodec.swift`.

use crate::state::{SessionState, StateKind};
use crate::FrameError;

/// First byte of every state frame. JSON frames start with `{`.
pub const MAGIC: u8 = b'S';

/// Fixed header length.
pub const HEADER_LEN: usize = 13;

/// How often the host renews an interval state.
pub const HEARTBEAT_MS: u64 = 5_000;

/// When a phone should consider an interval dead. Slightly over two missed beats.
pub const STALE_AFTER_MS: u64 = 12_000;

/// What a frame is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flags(pub u8);

impl Flags {
    pub const HEARTBEAT: u8 = 0b0000_0001;
    pub const APPEND: u8 = 0b0000_0010;
    pub const SNAPSHOT: u8 = 0b0000_0100;
    pub const FINAL: u8 = 0b0000_1000;

    pub fn new(bits: u8) -> Self {
        Self(bits)
    }

    pub fn bits(self) -> u8 {
        self.0
    }

    pub fn has(self, flag: u8) -> bool {
        self.0 & flag != 0
    }
}

/// One frame of the state channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateFrame {
    pub state: SessionState,
    pub interval: u32,
    pub text_seq: u32,
    pub flags: Flags,
    pub text: String,
}

impl StateFrame {
    pub fn begin(state: SessionState, interval: u32, text: &str) -> Self {
        let carries = state.carries_text();
        Self {
            state,
            interval,
            text_seq: 0,
            flags: Flags::new(if carries {
                Flags::SNAPSHOT | Flags::APPEND
            } else {
                0
            }),
            text: if carries {
                text.to_string()
            } else {
                String::new()
            },
        }
    }

    pub fn heartbeat(state: SessionState, interval: u32) -> Self {
        Self {
            state,
            interval,
            text_seq: 0,
            flags: Flags::new(Flags::HEARTBEAT),
            text: String::new(),
        }
    }

    pub fn append(state: SessionState, interval: u32, text_seq: u32, chunk: &str) -> Self {
        Self {
            state,
            interval,
            text_seq,
            flags: Flags::new(Flags::APPEND),
            text: chunk.to_string(),
        }
    }

    pub fn snapshot(state: SessionState, interval: u32, text_seq: u32, text: &str) -> Self {
        Self {
            state,
            interval,
            text_seq,
            flags: Flags::new(Flags::SNAPSHOT | Flags::APPEND),
            text: text.to_string(),
        }
    }

    pub fn finish(state: SessionState, interval: u32, text_seq: u32) -> Self {
        Self {
            state,
            interval,
            text_seq,
            flags: Flags::new(Flags::FINAL),
            text: String::new(),
        }
    }

    pub fn is_heartbeat(&self) -> bool {
        self.flags.has(Flags::HEARTBEAT)
    }

    pub fn is_terminal(&self) -> bool {
        self.state.kind() == StateKind::Terminal
    }

    /// Encode to bytes. A payload longer than `u16::MAX` is cut on a char boundary
    /// so the length prefix still describes the bytes that follow.
    pub fn encode(&self) -> Vec<u8> {
        let mut payload = self.text.as_bytes();
        if payload.len() > u16::MAX as usize {
            let mut take = u16::MAX as usize;
            while take > 0 && !self.text.is_char_boundary(take) {
                take -= 1;
            }
            payload = &payload[..take];
        }
        let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
        out.push(MAGIC);
        out.push(self.state.code());
        out.push(self.flags.bits());
        out.extend_from_slice(&self.interval.to_be_bytes());
        out.extend_from_slice(&self.text_seq.to_be_bytes());
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    /// Decode, rejecting anything this build cannot honour.
    pub fn decode(bytes: &[u8]) -> Result<Self, FrameError> {
        if bytes.len() < HEADER_LEN {
            return Err(FrameError::Truncated);
        }
        if bytes[0] != MAGIC {
            return Err(FrameError::NotAStateFrame);
        }
        let state = SessionState::from_code(bytes[1]).ok_or(FrameError::UnknownState(bytes[1]))?;
        let flags = Flags::new(bytes[2]);
        let interval = u32::from_be_bytes([bytes[3], bytes[4], bytes[5], bytes[6]]);
        let text_seq = u32::from_be_bytes([bytes[7], bytes[8], bytes[9], bytes[10]]);
        let len = u16::from_be_bytes([bytes[11], bytes[12]]) as usize;
        if bytes.len() != HEADER_LEN + len {
            return Err(FrameError::LengthMismatch);
        }
        let has_text = flags.has(Flags::APPEND);
        if flags.has(Flags::HEARTBEAT) && (has_text || len != 0) {
            return Err(FrameError::ContradictoryFlags);
        }
        if !has_text && len != 0 {
            return Err(FrameError::ContradictoryFlags);
        }
        if has_text && !state.carries_text() {
            return Err(FrameError::TextNotAllowed(state.code()));
        }
        let text = std::str::from_utf8(&bytes[HEADER_LEN..])
            .map_err(|_| FrameError::NotUtf8)?
            .to_string();
        Ok(Self {
            state,
            interval,
            text_seq,
            flags,
            text,
        })
    }
}

/// What the display should do after a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Began,
    Renewed,
    Updated,
    Finished,
    Stale,
}

/// The phone's view of one session's state channel.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StateChannel {
    interval: Option<u32>,
    state: Option<SessionState>,
    text: String,
    last_at_ms: i64,
    finished: bool,
}

impl StateChannel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn interval(&self) -> Option<u32> {
        self.interval
    }
    pub fn state(&self) -> Option<SessionState> {
        self.state
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn finished(&self) -> bool {
        self.finished
    }

    pub fn apply(&mut self, frame: &StateFrame, now_ms: i64) -> Applied {
        if let Some(current) = self.interval {
            if frame.interval < current {
                return Applied::Stale;
            }
            if frame.interval > current {
                return self.begin(frame, now_ms);
            }
            self.last_at_ms = now_ms;
            if frame.is_heartbeat() {
                return Applied::Renewed;
            }
            if frame.flags.has(Flags::SNAPSHOT) {
                self.text = frame.text.clone();
            } else if frame.flags.has(Flags::APPEND) {
                if frame.text_seq != self.text.len() as u32 {
                    return Applied::Stale;
                }
                self.text.push_str(&frame.text);
            }
            if frame.flags.has(Flags::FINAL) {
                self.finished = true;
                return Applied::Finished;
            }
            return Applied::Updated;
        }
        self.begin(frame, now_ms)
    }

    fn begin(&mut self, frame: &StateFrame, now_ms: i64) -> Applied {
        self.interval = Some(frame.interval);
        self.state = Some(frame.state);
        self.text = if frame.flags.has(Flags::SNAPSHOT) || frame.flags.has(Flags::APPEND) {
            frame.text.clone()
        } else {
            String::new()
        };
        self.finished = frame.flags.has(Flags::FINAL);
        self.last_at_ms = now_ms;
        Applied::Began
    }

    /// A terminal state never goes stale. An interval that has not started does not either.
    pub fn is_stale(&self, now_ms: i64) -> bool {
        let Some(state) = self.state else {
            return false;
        };
        if !state.needs_heartbeat() {
            return false;
        }
        now_ms.saturating_sub(self.last_at_ms) > STALE_AFTER_MS as i64
    }
}
