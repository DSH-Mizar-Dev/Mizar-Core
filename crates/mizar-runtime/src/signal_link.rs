//! Signaling without a socket.
//!
//! `WebSocketSignalingTransport` encodes outbound frames, skips binary, drops
//! text that is not a signal, and ends the channel on a transport error.
//! There is no reconnect here. The caller moves the text.

use std::collections::VecDeque;

use mizar_protocol::{decode_signal, encode_signal, Signal};

/// Why `send` did not encode a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignalLinkError {
    /// `close` already ran.
    Closed,
    /// The underlying transport failed. The connection owns retry.
    Failed,
}

/// One signaling direction pair. Outbound text is what the socket would send.
pub struct SignalLink {
    closed: bool,
    failed: bool,
    outbound: VecDeque<String>,
    inbound: VecDeque<Signal>,
}

impl SignalLink {
    /// An open link with nothing queued.
    pub fn new() -> Self {
        Self {
            closed: false,
            failed: false,
            outbound: VecDeque::new(),
            inbound: VecDeque::new(),
        }
    }

    /// The link no longer accepts sends or frames.
    pub fn is_finished(&self) -> bool {
        self.closed || self.failed
    }

    /// Encode one signal. A finished link refuses the send.
    pub fn send(&mut self, signal: &Signal) -> Result<(), SignalLinkError> {
        if self.closed {
            return Err(SignalLinkError::Closed);
        }
        if self.failed {
            return Err(SignalLinkError::Failed);
        }
        self.outbound.push_back(encode_signal(signal));
        Ok(())
    }

    /// Text from the socket. Undecodable JSON is dropped and the link stays up.
    pub fn push_text(&mut self, text: &str) {
        if self.is_finished() {
            return;
        }
        if let Ok(signal) = decode_signal(text) {
            self.inbound.push_back(signal);
        }
    }

    /// Binary is not a signal. The frame is ignored, finished or not.
    pub fn push_binary(&mut self) {
        let _ = self.closed;
    }

    /// The socket failed. Later sends fail and later frames are ignored.
    pub fn fail(&mut self) {
        self.failed = true;
    }

    /// Local close. A second close does nothing.
    pub fn close(&mut self) {
        self.closed = true;
    }

    /// Next decoded signal, if one is waiting.
    pub fn pop(&mut self) -> Option<Signal> {
        self.inbound.pop_front()
    }

    /// Text this link wants written to the socket, in send order.
    pub fn drain_outbound(&mut self) -> Vec<String> {
        self.outbound.drain(..).collect()
    }
}

impl Default for SignalLink {
    fn default() -> Self {
        Self::new()
    }
}
