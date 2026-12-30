//! Mizar frames over an already opened punch session.
//!
//! `connect` accepts only `mizar-net://dial?t=...`. A ticket that does not name
//! this session's remote endpoint is `P2P_TICKET_INVALID`, and nothing is sent.
//! Bytes that survive the punch are classified the way the phone transport
//! classifies them: UTF-8 whose first non-whitespace character is `{` is a text
//! frame, and everything else is binary.

use mizar_protocol::{MizarError, Ticket};

use crate::connection::{ConnectFailure, Inbound, ScriptedSocket};
use crate::punch_session::PunchSession;

type RemoteReply = Box<dyn FnMut(&[u8]) -> Option<Vec<u8>>>;

/// One punched pair. The remote side answers application messages.
pub struct PunchFrameSocket {
    local: PunchSession,
    remote: PunchSession,
    now_ms: u64,
    connected: bool,
    closed: bool,
    remote_reply: RemoteReply,
}

impl PunchFrameSocket {
    /// `local` is the dialer. `remote_reply` runs on each reassembled remote message.
    pub fn pair(
        local: PunchSession,
        remote: PunchSession,
        remote_reply: impl FnMut(&[u8]) -> Option<Vec<u8>> + 'static,
    ) -> Self {
        Self {
            local,
            remote,
            now_ms: 0,
            connected: false,
            closed: false,
            remote_reply: Box::new(remote_reply),
        }
    }

    /// Move datagrams until neither side has anything new to say.
    fn exchange(&mut self) {
        for _ in 0..8 {
            let mut progressed = false;
            for packet in self.local.drain_outbound() {
                progressed = true;
                self.remote.receive_datagram(&packet, self.now_ms);
            }
            while let Some(message) = self.remote.pop_message() {
                progressed = true;
                if let Some(reply) = (self.remote_reply)(&message) {
                    let _ = self.remote.send(&reply, self.now_ms);
                }
            }
            for packet in self.remote.drain_outbound() {
                progressed = true;
                self.local.receive_datagram(&packet, self.now_ms);
            }
            if !progressed {
                break;
            }
        }
    }
}

impl ScriptedSocket for PunchFrameSocket {
    fn connect(&mut self, url: &str, _headers: &[(&str, &str)]) -> Result<(), ConnectFailure> {
        if self.closed || self.connected {
            return Err(ConnectFailure::Mizar(MizarError::new(
                "SOCKET_CLOSED",
                "the transport is already connected",
                true,
            )));
        }
        let ticket =
            Ticket::from_dial_url(url).map_err(|_| ConnectFailure::Mizar(ticket_invalid()))?;
        if ticket.endpoint_id != self.local.remote_endpoint_id {
            return Err(ConnectFailure::Mizar(ticket_invalid()));
        }
        self.connected = true;
        Ok(())
    }

    fn send(&mut self, text: &str) -> Result<(), ConnectFailure> {
        if self.closed || !self.connected {
            return Err(ConnectFailure::Mizar(MizarError::new(
                "SOCKET_CLOSED",
                "the socket is not open",
                true,
            )));
        }
        self.local.send(text.as_bytes(), self.now_ms).map_err(|_| {
            ConnectFailure::Mizar(MizarError::new("SOCKET_CLOSED", "the stream closed", true))
        })?;
        self.exchange();
        Ok(())
    }

    fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.local.close();
        self.exchange();
    }

    fn pop_inbound(&mut self) -> Result<Option<Inbound>, ConnectFailure> {
        if self.closed {
            return Ok(None);
        }
        self.exchange();
        Ok(self.local.pop_message().map(classify))
    }
}

fn ticket_invalid() -> MizarError {
    MizarError::new("P2P_TICKET_INVALID", "the ticket could not be used", false)
}

fn classify(data: Vec<u8>) -> Inbound {
    if let Ok(text) = std::str::from_utf8(&data) {
        if text.chars().find(|ch| !ch.is_whitespace()) == Some('{') {
            return Inbound::Text(text.to_string());
        }
    }
    Inbound::Binary(data)
}
