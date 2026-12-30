//! Socket the shell opens. The pump writes dial and text here. The shell
//! delivers inbound frames through `CoreHandle`, not through this queue.
//! A `mizar-net://` URL is refused: this is not a punch transport.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use mizar_protocol::MizarError;
use mizar_runtime::{ConnectFailure, ScriptedSocket};

#[derive(Debug)]
pub(crate) enum BridgeOut {
    Dial(String),
    Text(String),
    Close,
}

#[derive(Debug, Default)]
pub(crate) struct BridgeQueue {
    pub(crate) outbound: VecDeque<BridgeOut>,
}

pub(crate) struct BridgeSocket {
    pub(crate) queue: Arc<Mutex<BridgeQueue>>,
}

impl ScriptedSocket for BridgeSocket {
    fn connect(&mut self, url: &str, _headers: &[(&str, &str)]) -> Result<(), ConnectFailure> {
        if url.starts_with("mizar-net:") {
            return Err(ConnectFailure::Mizar(MizarError::new(
                "P2P_TICKET_INVALID",
                "the ticket could not be used",
                false,
            )));
        }
        lock(&self.queue)
            .outbound
            .push_back(BridgeOut::Dial(url.to_string()));
        Ok(())
    }

    fn send(&mut self, text: &str) -> Result<(), ConnectFailure> {
        lock(&self.queue)
            .outbound
            .push_back(BridgeOut::Text(text.to_string()));
        Ok(())
    }

    fn close(&mut self) {
        lock(&self.queue).outbound.push_back(BridgeOut::Close);
    }
}

fn lock(queue: &Mutex<BridgeQueue>) -> std::sync::MutexGuard<'_, BridgeQueue> {
    queue.lock().unwrap_or_else(|error| error.into_inner())
}
