//! MizarNet signaling JSON.
//!
//! The envelope is `{"v":1,"type":...}`. A missing token is omitted, not
//! written as null. Candidate kinds use ICE's names: `host`, `srflx`, `relay`.
//! Unknown versions and unknown types are refused. An undecodable frame is the
//! caller's to drop.

use std::collections::BTreeMap;

use crate::json::{parse_json, JsonValue};

/// Why a signaling frame was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignalError {
    /// The text is not the object this decoder knows how to read.
    Malformed,
    /// `v` is present and is not 1.
    UnsupportedVersion,
    /// `type` is present and is not hello, candidates, or bye.
    UnknownType,
}

/// Where a candidate address came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CandidateKind {
    /// An address on a local interface.
    Host,
    /// The public side of a NAT, as a STUN server observed it.
    ServerReflexive,
    /// An allocation on a relay.
    Relay,
}

impl CandidateKind {
    /// ICE type preference. Host beats server-reflexive beats relay.
    pub fn type_preference(self) -> i64 {
        match self {
            Self::Host => 126,
            Self::ServerReflexive => 100,
            Self::Relay => 0,
        }
    }

    fn as_wire(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::ServerReflexive => "srflx",
            Self::Relay => "relay",
        }
    }

    fn from_wire(text: &str) -> Option<Self> {
        match text {
            "host" => Some(Self::Host),
            "srflx" => Some(Self::ServerReflexive),
            "relay" => Some(Self::Relay),
            _ => None,
        }
    }
}

/// One address a peer may answer on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Candidate {
    /// Host, server-reflexive, or relay.
    pub kind: CandidateKind,
    /// IPv4, IPv6, or a host name.
    pub address: String,
    /// UDP port.
    pub port: u16,
    /// ICE-style priority. Higher is tried first.
    pub priority: i64,
}

impl Candidate {
    /// Priority is `(type << 24) | ((local_preference & 0xffff) << 8) | 1`.
    pub fn new(
        kind: CandidateKind,
        address: impl Into<String>,
        port: u16,
        local_preference: i64,
    ) -> Self {
        let preference = i64::from((local_preference as u32) & 0xffff);
        Self {
            kind,
            address: address.into(),
            port,
            priority: (kind.type_preference() << 24) | (preference << 8) | 1,
        }
    }
}

/// Best candidate first. Equal priorities keep their incoming order.
pub fn sort_by_priority(candidates: &mut [Candidate]) {
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.priority));
}

/// "I am this key, and here is where I am."
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SignalHello {
    /// Announcing endpoint id.
    pub endpoint_id: String,
    /// Addresses, in the order the sender listed them.
    pub candidates: Vec<Candidate>,
    /// Pairing token. Absent on the desktop's hello.
    pub token: Option<String>,
}

/// One signaling message.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Signal {
    /// An endpoint announcement.
    Hello(SignalHello),
    /// Addresses gathered after the hello.
    Candidates(Vec<Candidate>),
    /// Best-effort departure.
    Bye { reason: String },
}

/// Sorted-key JSON. A missing token is left out of the object.
pub fn encode_signal(signal: &Signal) -> String {
    let mut object = BTreeMap::new();
    object.insert("v".to_string(), JsonValue::Integer(1));
    match signal {
        Signal::Hello(hello) => {
            object.insert("type".to_string(), json_string("hello"));
            object.insert("endpointId".to_string(), json_string(&hello.endpoint_id));
            object.insert(
                "candidates".to_string(),
                JsonValue::Array(hello.candidates.iter().map(candidate_json).collect()),
            );
            if let Some(token) = &hello.token {
                object.insert("token".to_string(), json_string(token));
            }
        }
        Signal::Candidates(candidates) => {
            object.insert("type".to_string(), json_string("candidates"));
            object.insert(
                "candidates".to_string(),
                JsonValue::Array(candidates.iter().map(candidate_json).collect()),
            );
        }
        Signal::Bye { reason } => {
            object.insert("type".to_string(), json_string("bye"));
            object.insert("reason".to_string(), json_string(reason));
        }
    }
    JsonValue::Object(object).to_json()
}

/// Decode one frame. `v` other than 1 and an unknown `type` are errors.
pub fn decode_signal(text: &str) -> Result<Signal, SignalError> {
    let root = parse_json(text).map_err(|_| SignalError::Malformed)?;
    let object = match &root {
        JsonValue::Object(members) => members,
        _ => return Err(SignalError::Malformed),
    };
    let version = object
        .get("v")
        .and_then(JsonValue::as_i64)
        .ok_or(SignalError::Malformed)?;
    if version != 1 {
        return Err(SignalError::UnsupportedVersion);
    }
    match object.get("type").and_then(JsonValue::as_str) {
        Some("hello") => Ok(Signal::Hello(SignalHello {
            endpoint_id: required_string(object, "endpointId")?,
            candidates: optional_candidates(object)?,
            token: optional_string(object, "token")?,
        })),
        Some("candidates") => Ok(Signal::Candidates(optional_candidates(object)?)),
        Some("bye") => Ok(Signal::Bye {
            reason: required_string(object, "reason")?,
        }),
        Some(_) => Err(SignalError::UnknownType),
        None => Err(SignalError::Malformed),
    }
}

fn json_string(text: &str) -> JsonValue {
    JsonValue::String(text.to_string())
}

fn candidate_json(candidate: &Candidate) -> JsonValue {
    let mut object = BTreeMap::new();
    object.insert("address".to_string(), json_string(&candidate.address));
    object.insert("kind".to_string(), json_string(candidate.kind.as_wire()));
    object.insert(
        "port".to_string(),
        JsonValue::Integer(i64::from(candidate.port)),
    );
    object.insert(
        "priority".to_string(),
        JsonValue::Integer(candidate.priority),
    );
    JsonValue::Object(object)
}

fn required_string(object: &BTreeMap<String, JsonValue>, key: &str) -> Result<String, SignalError> {
    object
        .get(key)
        .and_then(JsonValue::as_str)
        .map(str::to_string)
        .ok_or(SignalError::Malformed)
}

fn optional_string(
    object: &BTreeMap<String, JsonValue>,
    key: &str,
) -> Result<Option<String>, SignalError> {
    match object.get(key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_string()))
            .ok_or(SignalError::Malformed),
    }
}

fn optional_candidates(
    object: &BTreeMap<String, JsonValue>,
) -> Result<Vec<Candidate>, SignalError> {
    match object.get("candidates") {
        None | Some(JsonValue::Null) => Ok(Vec::new()),
        Some(JsonValue::Array(items)) => items.iter().map(decode_candidate).collect(),
        Some(_) => Err(SignalError::Malformed),
    }
}

fn decode_candidate(value: &JsonValue) -> Result<Candidate, SignalError> {
    let JsonValue::Object(object) = value else {
        return Err(SignalError::Malformed);
    };
    let kind = CandidateKind::from_wire(&required_string(object, "kind")?)
        .ok_or(SignalError::Malformed)?;
    let address = required_string(object, "address")?;
    let port = object
        .get("port")
        .and_then(JsonValue::as_i64)
        .and_then(|port| u16::try_from(port).ok())
        .ok_or(SignalError::Malformed)?;
    let priority = object
        .get("priority")
        .and_then(JsonValue::as_i64)
        .ok_or(SignalError::Malformed)?;
    Ok(Candidate {
        kind,
        address,
        port,
        priority,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        decode_signal, encode_signal, sort_by_priority, Candidate, CandidateKind, Signal,
        SignalError, SignalHello,
    };

    fn host(address: &str, preference: i64) -> Candidate {
        Candidate::new(CandidateKind::Host, address, 19390, preference)
    }

    #[test]
    fn priority_orders_host_then_reflexive_then_relay() {
        let lan = host("10.0.0.2", 100);
        let reflexive = Candidate::new(CandidateKind::ServerReflexive, "203.0.113.9", 40000, 100);
        let relay = Candidate::new(CandidateKind::Relay, "relay.example.com", 443, 100);
        assert!(lan.priority > reflexive.priority);
        assert!(reflexive.priority > relay.priority);
        let mut gathered = vec![relay.clone(), reflexive.clone(), lan.clone()];
        sort_by_priority(&mut gathered);
        assert_eq!(gathered, vec![lan.clone(), reflexive, relay]);
        let preferred = host("10.0.0.3", 200);
        let mut ties = vec![lan, preferred.clone()];
        sort_by_priority(&mut ties);
        assert_eq!(ties[0], preferred);
    }

    #[test]
    fn desktop_hello_keeps_ice_kind_names_and_omits_a_missing_token() {
        let text = r#"{"candidates":[{"address":"10.0.0.2","kind":"host","port":19390,"priority":1},{"address":"203.0.113.9","kind":"srflx","port":40000,"priority":2}],"endpointId":"x","type":"hello","v":1}"#;
        let Signal::Hello(hello) = decode_signal(text).unwrap() else {
            panic!("hello");
        };
        assert_eq!(
            hello
                .candidates
                .iter()
                .map(|candidate| candidate.kind)
                .collect::<Vec<_>>(),
            vec![CandidateKind::Host, CandidateKind::ServerReflexive]
        );
        assert_eq!(hello.token, None);
        let encoded = encode_signal(&Signal::Hello(SignalHello {
            endpoint_id: "x".to_string(),
            candidates: Vec::new(),
            token: None,
        }));
        assert_eq!(
            encoded,
            r#"{"candidates":[],"endpointId":"x","type":"hello","v":1}"#
        );
        assert!(!encoded.contains("token"));
    }

    #[test]
    fn token_round_trips_and_bad_frames_are_refused() {
        let signal = Signal::Hello(SignalHello {
            endpoint_id: "phone".to_string(),
            candidates: vec![host("10.0.0.2", 0)],
            token: Some("device-token".to_string()),
        });
        let encoded = encode_signal(&signal);
        assert!(encoded.contains("\"token\":\"device-token\""));
        assert_eq!(decode_signal(&encoded).unwrap(), signal);
        assert!(encode_signal(&Signal::Bye {
            reason: "gone".to_string()
        })
        .contains("\"reason\":\"gone\""));
        assert_eq!(
            decode_signal(r#"{"reason":"x","type":"bye","v":2}"#),
            Err(SignalError::UnsupportedVersion)
        );
        assert_eq!(
            decode_signal(r#"{"type":"nope","v":1}"#),
            Err(SignalError::UnknownType)
        );
        assert_eq!(
            decode_signal(r#"{"type":"hello","v":1}"#),
            Err(SignalError::Malformed)
        );
    }
}
