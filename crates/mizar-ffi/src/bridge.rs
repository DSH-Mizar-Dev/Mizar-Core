//! Socket the shell opens. The pump writes dial and text here. The shell
//! delivers inbound frames through `CoreHandle`, not through this queue.
//! A `mizar-net://` URL is refused: this is not a punch transport.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use mizar_protocol::MizarError;
use mizar_runtime::{ConnectFailure, ScriptedSocket};

#[derive(Debug)]
pub(crate) enum BridgeOut {
    Dial {
        url: String,
        headers: Vec<(String, String)>,
    },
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
    fn connect(&mut self, url: &str, headers: &[(&str, &str)]) -> Result<(), ConnectFailure> {
        if url.starts_with("mizar-net:") {
            return Err(ConnectFailure::Mizar(MizarError::new(
                "P2P_TICKET_INVALID",
                "the ticket could not be used",
                false,
            )));
        }
        lock(&self.queue).outbound.push_back(BridgeOut::Dial {
            url: url.to_string(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
        });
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
