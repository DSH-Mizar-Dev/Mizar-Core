//! The state-channel fixture is shared with iOS and the desktop host.

use mizar_protocol::{parse_json, JsonValue, StateFrame, HEADER_LEN, MAGIC};

#[test]
fn vendored_fixture_round_trips_every_frame() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/state-frames.json"
    );
    let text = std::fs::read_to_string(path).expect("vendored state-frames.json");
    assert_frames(&text);
}

#[test]
fn sibling_ios_fixture_matches_when_the_workspace_is_checked_out() {
    let sibling = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../iOS/protocol/fixtures/state-frames.json"
    );
    let Ok(ios) = std::fs::read(sibling) else {
        return;
    };
    let vendored = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/state-frames.json"
    ))
    .unwrap();
    assert_eq!(
        ios, vendored,
        "Mizar-Core fixture drifted from iOS/protocol/fixtures/state-frames.json"
    );
}

fn assert_frames(text: &str) {
    let root = parse_json(text).expect("fixture JSON");
    assert_eq!(
        root.get("header").and_then(JsonValue::as_i64),
        Some(i64::try_from(HEADER_LEN).unwrap())
    );
    assert_eq!(root.get("magic").and_then(JsonValue::as_str), Some("0x53"));
    let frames = match root.get("frames") {
        Some(JsonValue::Array(frames)) => frames,
        _ => panic!("frames array missing"),
    };
    assert!(!frames.is_empty());
    for frame in frames {
        let name = frame
            .get("name")
            .and_then(JsonValue::as_str)
            .unwrap_or("unnamed");
        let hex = frame.get("hex").and_then(JsonValue::as_str).unwrap_or("");
        let bytes = decode_hex(hex);
        assert_eq!(bytes.first().copied(), Some(MAGIC), "{name}");
        let decoded = StateFrame::decode(&bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            decoded.state.code() as i64,
            frame.get("state").and_then(JsonValue::as_i64).unwrap(),
            "{name}"
        );
        assert_eq!(
            decoded.interval as i64,
            frame.get("interval").and_then(JsonValue::as_i64).unwrap(),
            "{name}"
        );
        assert_eq!(
            decoded.text_seq as i64,
            frame.get("textSeq").and_then(JsonValue::as_i64).unwrap(),
            "{name}"
        );
        assert_eq!(
            decoded.flags.bits() as i64,
            frame.get("flags").and_then(JsonValue::as_i64).unwrap(),
            "{name}"
        );
        assert_eq!(
            decoded.text,
            frame.get("text").and_then(JsonValue::as_str).unwrap_or(""),
            "{name}"
        );
        assert_eq!(hex_encode(&decoded.encode()), hex, "{name} re-encode");
    }
}

fn decode_hex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "odd hex length");
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex digit"))
        .collect()
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}
