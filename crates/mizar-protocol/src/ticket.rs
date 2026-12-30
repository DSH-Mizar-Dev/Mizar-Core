//! MizarNet dial tickets.
//!
//! The wire form is base64url JSON with keys sorted and slashes escaped, the
//! same bytes `JSONEncoder.outputFormatting = [.sortedKeys]` produces. Knowing
//! a ticket lets a peer dial. It is not a credential. `encode` does not check
//! the endpoint id; `decode` refuses anything other than a 32-byte key.

use std::collections::BTreeMap;

use crate::identity::{base64url_decode, base64url_encode};
use crate::json::{parse_json, JsonValue};

/// Why a ticket or a dial URL was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TicketError {
    /// The text is not a version-1 ticket naming a 32-byte key.
    Invalid,
}

/// How to reach one endpoint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ticket {
    /// Format version. Only 1 is accepted.
    pub v: i64,
    /// Base64url of the far endpoint's 32-byte public key.
    pub endpoint_id: String,
    /// Relay origins that can carry signaling. Informational.
    pub relays: Vec<String>,
    /// Direct `host:port` hints, best guess first.
    pub direct: Vec<String>,
}

impl Ticket {
    /// A version-1 ticket. The endpoint id is not checked here.
    pub fn issue(endpoint_id: impl Into<String>, relays: Vec<String>, direct: Vec<String>) -> Self {
        Self {
            v: 1,
            endpoint_id: endpoint_id.into(),
            relays,
            direct,
        }
    }

    /// Base64url of the sorted-key JSON. Slashes are escaped so the bytes match
    /// Foundation's encoder.
    pub fn encode(&self) -> String {
        let mut members = BTreeMap::new();
        members.insert(
            "direct".to_string(),
            JsonValue::Array(self.direct.iter().cloned().map(JsonValue::String).collect()),
        );
        members.insert(
            "endpointId".to_string(),
            JsonValue::String(self.endpoint_id.clone()),
        );
        members.insert(
            "relays".to_string(),
            JsonValue::Array(self.relays.iter().cloned().map(JsonValue::String).collect()),
        );
        members.insert("v".to_string(), JsonValue::Integer(self.v));
        let json = JsonValue::Object(members).to_json().replace('/', r"\/");
        base64url_encode(json.as_bytes())
    }

    /// Parse the base64url wire form.
    pub fn decode(encoded: &str) -> Result<Self, TicketError> {
        let bytes = base64url_decode(encoded).map_err(|_| TicketError::Invalid)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| TicketError::Invalid)?;
        let value = parse_json(text).map_err(|_| TicketError::Invalid)?;
        let v = match value.get("v") {
            Some(JsonValue::Integer(v)) => *v,
            _ => return Err(TicketError::Invalid),
        };
        if v != 1 {
            return Err(TicketError::Invalid);
        }
        let endpoint_id = value
            .get("endpointId")
            .and_then(JsonValue::as_str)
            .ok_or(TicketError::Invalid)?
            .to_string();
        let key = base64url_decode(&endpoint_id).map_err(|_| TicketError::Invalid)?;
        if key.len() != 32 {
            return Err(TicketError::Invalid);
        }
        Ok(Self {
            v,
            endpoint_id,
            relays: strings(&value, "relays")?,
            direct: strings(&value, "direct")?,
        })
    }

    /// `mizar-net://dial?t=<ticket>`.
    pub fn dial_url(&self) -> String {
        format!("mizar-net://dial?t={}", self.encode())
    }

    /// Read a ticket back out of a dial URL.
    pub fn from_dial_url(url: &str) -> Result<Self, TicketError> {
        let rest = url
            .strip_prefix("mizar-net://")
            .ok_or(TicketError::Invalid)?;
        let (host, query) = rest.split_once('?').ok_or(TicketError::Invalid)?;
        if host.trim_end_matches('/') != "dial" {
            return Err(TicketError::Invalid);
        }
        let encoded = query
            .split('&')
            .find_map(|pair| {
                let (name, value) = pair.split_once('=')?;
                (name == "t").then_some(value)
            })
            .ok_or(TicketError::Invalid)?;
        Self::decode(encoded)
    }
}

/// The ticket named by a dial URL.
pub fn dial_url_ticket(url: &str) -> Result<Ticket, TicketError> {
    Ticket::from_dial_url(url)
}

fn strings(value: &JsonValue, key: &str) -> Result<Vec<String>, TicketError> {
    let Some(JsonValue::Array(items)) = value.get(key) else {
        return Err(TicketError::Invalid);
    };
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or(TicketError::Invalid)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::Ticket;

    #[test]
    fn swift_sorted_keys_round_trip() {
        let ticket = Ticket::issue(
            "endpoint-1",
            vec!["https://relay.example.com/r/ROOM".to_string()],
            Vec::new(),
        );
        let encoded = ticket.encode();
        assert_eq!(
            encoded,
            "eyJkaXJlY3QiOltdLCJlbmRwb2ludElkIjoiZW5kcG9pbnQtMSIsInJlbGF5cyI6WyJodHRwczpcL1wvcmVsYXkuZXhhbXBsZS5jb21cL3JcL1JPT00iXSwidiI6MX0"
        );
        assert!(Ticket::decode(&encoded).is_err());
        let url = ticket.dial_url();
        assert!(url.starts_with("mizar-net://dial?t="));
        assert!(Ticket::from_dial_url(&url).is_err());
    }

    #[test]
    fn a_32_byte_key_decodes() {
        let endpoint_id = crate::identity::base64url_encode(&[0x11; 32]);
        let ticket = Ticket::issue(
            endpoint_id.clone(),
            Vec::new(),
            vec!["10.0.0.2:1".to_string()],
        );
        let decoded = Ticket::decode(&ticket.encode()).unwrap();
        assert_eq!(decoded, ticket);
        assert_eq!(Ticket::from_dial_url(&ticket.dial_url()).unwrap(), ticket);
    }
}
