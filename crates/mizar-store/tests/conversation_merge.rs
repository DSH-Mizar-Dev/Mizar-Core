//! Behavior ports of iOS 1.0.4 ConversationTests / SettlingRunsTests /
//! NewestRunRecoveryTests / TurnResponseMetadataTests.

use mizar_protocol::{parse_json, JsonValue};
use mizar_store::{
    collapse_continuations_json, conversation_items_json, conversation_turns_json,
    merge_conversations_json, merge_turns_json, merge_unknown_echo_json,
    reclaim_stranded_prompts_json, repairing_overfolded_chains_json, settling_confirmed_runs_json,
    settling_stale_runs_json, stale_running_turn_json, ConversationItem, ConversationTurn,
    DeliveredFile, MessageRole, SwiftDate, TurnTokenUsage,
};
use serde_json::json;

fn parse(text: &str) -> JsonValue {
    parse_json(text).expect("valid JSON")
}

fn parse_result(result: Result<String, String>) -> JsonValue {
    match result {
        Ok(text) => parse(&text),
        Err(error) => panic!("expected Ok, got error: {error}"),
    }
}

fn array(value: &JsonValue) -> &[JsonValue] {
    match value {
        JsonValue::Array(items) => items,
        other => panic!("expected JSON array, got {other:?}"),
    }
}

fn get_str<'a>(value: &'a JsonValue, key: &str) -> Option<&'a str> {
    value.get(key).and_then(JsonValue::as_str)
}

fn get_i64(value: &JsonValue, key: &str) -> Option<i64> {
    value.get(key).and_then(JsonValue::as_i64)
}

fn get_f64(value: &JsonValue, key: &str) -> Option<f64> {
    value.get(key).and_then(JsonValue::as_f64)
}

fn ids(value: &JsonValue) -> Vec<&str> {
    array(value)
        .iter()
        .map(|item| get_str(item, "id").expect("item id"))
        .collect()
}

fn ref_from_ms(millis: f64) -> f64 {
    millis / 1000.0 - 978_307_200.0
}

fn assert_date(value: &JsonValue, key: &str, expected: f64) {
    let actual = get_f64(value, key).unwrap_or_else(|| panic!("missing date field {key}"));
    assert!(
        (actual - expected).abs() < 1e-6,
        "{key}: {actual} != {expected}"
    );
}

fn item_value(id: &str, kind: &str, text: &str, at: f64) -> serde_json::Value {
    if kind == "failure" {
        json!({"id": id, "kind": "failure", "message": text, "at": at})
    } else {
        json!({"id": id, "kind": kind, "text": text, "at": at})
    }
}

/// Builds a ConversationTurn JSON object from `(id, text, at)` prompts and steps.
fn turn_value(
    number: Option<i64>,
    prompts: &[(&str, &str, f64)],
    steps: &[(&str, &str, f64)],
) -> serde_json::Value {
    let mut object = serde_json::Map::new();
    if let Some(number) = number {
        object.insert("turn".to_string(), json!(number));
    }
    object.insert(
        "prompts".to_string(),
        serde_json::Value::Array(
            prompts
                .iter()
                .map(|(id, text, at)| item_value(id, "user", text, *at))
                .collect(),
        ),
    );
    object.insert(
        "steps".to_string(),
        serde_json::Value::Array(
            steps
                .iter()
                .map(|(id, text, at)| item_value(id, "assistant", text, *at))
                .collect(),
        ),
    );
    serde_json::Value::Object(object)
}

fn with_field(
    mut value: serde_json::Value,
    key: &str,
    field: serde_json::Value,
) -> serde_json::Value {
    value
        .as_object_mut()
        .expect("object")
        .insert(key.to_string(), field);
    value
}

fn date(seconds: f64) -> SwiftDate {
    SwiftDate::from_reference_seconds(seconds).unwrap()
}

fn message_item(id: &str, role: MessageRole, text: &str, at: f64) -> ConversationItem {
    ConversationItem::Message {
        id: id.to_string(),
        role,
        text: text.to_string(),
        at: date(at),
    }
}

// ---------------------------------------------------------------------------
// Flattening (`conversationItems()`)
// ---------------------------------------------------------------------------

#[test]
fn wrapped_user_message_flattens_to_reference_date_item() {
    let records = r#"[
      {"type":"event","event":{"type":"user/message","seq":8,"time":1791984791224,
        "data":{"content":[{"type":"text","text":"Reply with exactly: hello"}],
                  "source":{"kind":"user"},"role":"user"}}}
    ]"#;
    let output = parse_result(conversation_items_json(records));
    let items = array(&output);
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(get_str(item, "id"), Some("seq-8"));
    assert_eq!(get_str(item, "kind"), Some("user"));
    assert_eq!(get_str(item, "text"), Some("Reply with exactly: hello"));
    assert_date(item, "at", ref_from_ms(1_791_984_791_224.0));
}

#[test]
fn bare_records_match_wrapped_records_and_chunks_are_dropped() {
    let records = r#"[
      {"type":"assistant/message","seq":29,"time":1791089307181,
       "data":{"message":{"role":"assistant","content":[
         {"type":"reasoning","text":""},
         {"type":"text","text":"unwrapped reply"},
         {"type":"tool-call","id":"call_1","name":"bash","arguments":"{}"}
       ]}}},
      {"type":"chunks","event":{"type":"assistant/delta","seq":1,"time":1,"data":{}}}
    ]"#;
    let output = parse_result(conversation_items_json(records));
    let items = array(&output);
    assert_eq!(items.len(), 1);
    assert_eq!(get_str(&items[0], "id"), Some("seq-29"));
    assert_eq!(get_str(&items[0], "kind"), Some("assistant"));
    assert_eq!(get_str(&items[0], "text"), Some("unwrapped reply"));
}

#[test]
fn multipart_text_is_joined_and_nested_source_is_read() {
    let records = r#"[
      {"type":"event","event":{"type":"user/message","seq":1,"time":1,
        "data":{"source":{"kind":"user"},"content":[
          {"type":"text","text":"one"},
          {"type":"image","url":"x"},
          {"type":"text","text":"two"}
        ]}}},
      {"type":"event","event":{"type":"user/message","seq":2,"time":2,
        "data":{"message":{"source":{"kind":"user"}},
                "content":[{"type":"text","text":"nested"}]}}}
    ]"#;
    let output = parse_result(conversation_items_json(records));
    let items = array(&output);
    assert_eq!(items.len(), 2);
    assert_eq!(get_str(&items[0], "text"), Some("one\ntwo"));
    assert_eq!(get_str(&items[1], "text"), Some("nested"));
}

#[test]
fn only_user_authored_messages_pass_the_source_allowlist() {
    let records = r#"[
      {"type":"event","event":{"type":"user/message","seq":1,"time":1,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"mine"}]}}},
      {"type":"event","event":{"type":"user/message","seq":2,"time":2,
        "data":{"source":{"kind":"runtime-context"},"content":[{"type":"text","text":"ctx"}]}}},
      {"type":"event","event":{"type":"user/message","seq":3,"time":3,
        "data":{"source":{"kind":"skill-catalog"},"content":[{"type":"text","text":"skills"}]}}},
      {"type":"event","event":{"type":"user/message","seq":4,"time":4,
        "data":{"source":{"kind":"tool-jobs"},"content":[{"type":"text","text":"job"}]}}},
      {"type":"event","event":{"type":"user/message","seq":5,"time":5,
        "data":{"content":[{"type":"text","text":"no source"}]}}},
      {"type":"event","event":{"type":"user/message","seq":6,"time":6,
        "data":{"source":{"kind":"runtime-context"},
                "message":{"source":{"kind":"user"}},
                "content":[{"type":"text","text":"direct blocks nested"}]}}},
      {"type":"event","event":{"type":"user/message","seq":7,"time":7,
        "data":{"message":{"source":{"kind":"user"}},
                "content":[{"type":"text","text":"nested"}]}}}
    ]"#;
    let output = parse_result(conversation_items_json(records));
    assert_eq!(ids(&output), vec!["seq-1", "seq-7"]);
    assert_eq!(
        array(&output)
            .iter()
            .map(|item| get_str(item, "text").unwrap())
            .collect::<Vec<_>>(),
        vec!["mine", "nested"]
    );
}

#[test]
fn assistant_without_text_uses_stop_reason_fallbacks() {
    let records = r#"[
      {"type":"event","event":{"type":"assistant/message","seq":15,"time":2,
        "data":{"turn":1,"message":{"content":[]},
                "stopReason":{"message":"no API key"}}}},
      {"type":"event","event":{"type":"assistant/message","seq":16,"time":3,
        "data":{"message":{"content":[]},"error":{"message":"boom"}}}},
      {"type":"event","event":{"type":"assistant/message","seq":17,"time":4,
        "data":{"message":{"content":[],"stopReason":{"message":"nested"}}}}},
      {"type":"event","event":{"type":"assistant/message","seq":18,"time":5,
        "data":{"message":{"content":[{"type":"tool-call","id":"c"}]}}}},
      {"type":"event","event":{"type":"assistant/message","seq":19,"time":6,
        "data":{"content":[{"type":"text","text":""}]}}},
      {"type":"event","event":{"type":"assistant/message","seq":20,"time":7,
        "data":{"content":[{"type":"text","text":"from data content"}]}}}
    ]"#;
    let output = parse_result(conversation_items_json(records));
    let items = array(&output);
    assert_eq!(
        ids(&output),
        vec!["seq-15", "seq-16", "seq-17", "seq-19", "seq-20"]
    );
    assert_eq!(get_str(&items[0], "kind"), Some("failure"));
    assert_eq!(get_str(&items[0], "message"), Some("no API key"));
    assert_eq!(get_str(&items[1], "message"), Some("boom"));
    assert_eq!(get_str(&items[2], "message"), Some("nested"));
    assert_eq!(get_str(&items[3], "kind"), Some("assistant"));
    assert_eq!(get_str(&items[3], "text"), Some(""));
    assert_eq!(get_str(&items[4], "text"), Some("from data content"));
}

#[test]
fn notice_system_message_and_bookkeeping_records() {
    let records = r#"[
      {"type":"event","event":{"type":"notice","seq":1,"time":1,
        "data":{"text":"Context compacted"}}},
      {"type":"event","event":{"type":"notice","seq":2,"time":2,
        "data":{"content":[{"type":"text","text":"from parts"}]}}},
      {"type":"event","event":{"type":"notice","seq":3,"time":3,
        "data":{"text":"","content":[{"type":"text","text":"ignored"}]}}},
      {"type":"event","event":{"type":"system/message","seq":4,"time":4,
        "data":{"message":{"content":[{"type":"text","text":"prompt"}]}}}},
      {"type":"event","event":{"type":"permission/preset","seq":5,"time":5,"data":{}}},
      {"type":"event","event":{"type":"something/entirely-new","seq":6,"time":6,"data":{}}}
    ]"#;
    let output = parse_result(conversation_items_json(records));
    let items = array(&output);
    assert_eq!(items.len(), 2);
    assert_eq!(get_str(&items[0], "kind"), Some("notice"));
    assert_eq!(get_str(&items[0], "text"), Some("Context compacted"));
    assert_eq!(get_str(&items[1], "kind"), Some("notice"));
    assert_eq!(get_str(&items[1], "text"), Some("from parts"));
}

#[test]
fn duplicate_ids_and_consecutive_identical_messages_collapse() {
    let records = r#"[
      {"type":"event","event":{"type":"user/message","seq":8,"time":1,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"hello"}]}}},
      {"type":"event","event":{"type":"user/message","seq":9,"time":1,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"hello"}]}}},
      {"type":"event","event":{"type":"user/message","seq":10,"time":2,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"world"}]}}},
      {"type":"event","event":{"type":"user/message","seq":11,"time":3,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"hello"}]}}},
      {"type":"event","event":{"type":"user/message","seq":12,"time":4,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"hello"}]}}},
      {"type":"event","event":{"type":"user/message","seq":13,"time":5,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"A"}]}}},
      {"type":"event","event":{"type":"user/message","seq":13,"time":6,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"B"}]}}},
      {"type":"event","event":{"type":"assistant/message","seq":14,"time":7,
        "data":{"content":[{"type":"text","text":"A"}]}}}
    ]"#;
    let output = parse_result(conversation_items_json(records));
    assert_eq!(
        ids(&output),
        vec!["seq-8", "seq-10", "seq-11", "seq-13", "seq-14"]
    );
    let items = array(&output);
    assert_eq!(get_str(&items[3], "text"), Some("A"));
    assert_eq!(get_str(&items[4], "kind"), Some("assistant"));
}

#[test]
fn record_ids_fall_back_and_large_seqs_stay_exact() {
    let records = r#"[
      {"type":"event","event":{"type":"notice","time":5,"data":{"text":"n"}}},
      {"type":"event","event":{"type":"user/message","time":6,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"u"}]}}},
      {"type":"event","event":{"type":"assistant/message","time":7,
        "data":{"content":[{"type":"text","text":"a"}]}}},
      {"type":"event","event":{"type":"notice","seq":7.0,"time":8,"data":{"text":"float seq"}}},
      {"type":"event","event":{"type":"user/message","seq":1798025100803000001,"time":9,
        "data":{"source":{"kind":"user"},"content":[{"type":"text","text":"large"}]}}}
    ]"#;
    let output = parse_result(conversation_items_json(records));
    assert_eq!(
        ids(&output),
        vec![
            "unknown-notice",
            "unknown-user/message",
            "unknown-assistant/message",
            "seq-7",
            "seq-1798025100803000001"
        ]
    );
}

// ---------------------------------------------------------------------------
// Grouping (`conversationTurns()`)
// ---------------------------------------------------------------------------

#[test]
fn full_turn_groups_prompt_steps_usage_branch_and_deliverables() {
    let result = r#"{
      "sessionId":"s1","asOfSeq":8,"hasMore":false,"records":[
        {"type":"event","event":{"type":"turn/start","seq":4,"time":1791984791224,
          "data":{"turn":1}}},
        {"type":"event","event":{"type":"user/message","seq":5,"time":1791984791300,
          "data":{"content":[{"type":"text","text":"写一份报告"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"step/start","seq":6,"time":1791984791350,
          "data":{"turn":1,"step":1}}},
        {"type":"event","event":{"type":"assistant/message","seq":7,"time":1791984791400,
          "data":{"turn":1,"step":1,"message":{"role":"assistant",
            "content":[{"type":"text","text":"已完成。"}]}}}},
        {"type":"event","event":{"type":"turn/end","seq":8,"time":1791984791500,
          "data":{"turn":1,"reason":{"kind":"completed"},
            "mizarTokenUsage":{"totalTokens":123},
            "mizarBranchUnavailable":false,
            "mizarDeliverables":[
              {"path":"docs/report.md","description":"根因报告"},
              {"path":" Build/shot.pdf "}
            ]}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(get_i64(turn, "turn"), Some(1));
    assert_eq!(get_i64(turn, "lastTurn"), Some(1));
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["seq-5"]);
    assert_eq!(ids(turn.get("steps").unwrap()), vec!["seq-7"]);
    assert_eq!(get_i64(turn, "stepCount"), Some(1));
    assert_date(turn, "startedAt", ref_from_ms(1_791_984_791_224.0));
    assert_date(turn, "endedAt", ref_from_ms(1_791_984_791_500.0));
    assert_eq!(get_str(turn, "endedReason"), Some("completed"));
    assert_eq!(get_i64(turn, "firstSeq"), Some(4));
    assert_eq!(get_i64(turn, "endSeq"), Some(8));
    assert_eq!(
        get_i64(turn.get("tokenUsage").unwrap(), "totalTokens"),
        Some(123)
    );
    assert_eq!(
        turn.get("branchUnavailable").and_then(JsonValue::as_bool),
        Some(false)
    );
    let deliverables = array(turn.get("deliverables").unwrap());
    assert_eq!(deliverables.len(), 2);
    assert_eq!(get_str(&deliverables[0], "path"), Some("docs/report.md"));
    assert_eq!(get_str(&deliverables[0], "description"), Some("根因报告"));
    assert_eq!(get_str(&deliverables[1], "path"), Some("Build/shot.pdf"));
    assert!(deliverables[1].get("description").is_none());
    assert!(turn.get("endInferred").is_none());
}

#[test]
fn deliverable_payload_trims_and_drops_malformed_entries() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":1,"time":1,
          "data":{"turn":1}}},
        {"type":"event","event":{"type":"assistant/message","seq":2,"time":2,
          "data":{"turn":1,"message":{"content":[{"type":"text","text":"ok"}]}}}},
        {"type":"event","event":{"type":"turn/end","seq":3,"time":3,
          "data":{"turn":1,"reason":{"kind":"completed"},
            "mizarDeliverables":[
              {"description":"no path here"},
              {"path":"   "},
              "not an object",
              {"path":"  ././docs/a.md  ","description":"   "},
              {"path":"./b.pdf","description":"  A report  "},
              {"path":"c.md","detail":"wire detail ignored"}
            ]}}},
        {"type":"event","event":{"type":"turn/start","seq":10,"time":10,
          "data":{"turn":2}}},
        {"type":"event","event":{"type":"turn/end","seq":11,"time":11,
          "data":{"turn":2,"reason":{"kind":"completed"},"mizarDeliverables":[]}}},
        {"type":"event","event":{"type":"turn/start","seq":20,"time":20,
          "data":{"turn":3}}},
        {"type":"event","event":{"type":"turn/end","seq":21,"time":21,
          "data":{"turn":3,"reason":{"kind":"completed"},"mizarDeliverables":null}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turns = array(&output);
    assert_eq!(turns.len(), 3);
    let files = array(turns[0].get("deliverables").unwrap());
    assert_eq!(files.len(), 3);
    assert_eq!(get_str(&files[0], "path"), Some("docs/a.md"));
    assert!(files[0].get("description").is_none());
    assert_eq!(get_str(&files[1], "path"), Some("b.pdf"));
    assert_eq!(get_str(&files[1], "description"), Some("A report"));
    assert_eq!(get_str(&files[2], "path"), Some("c.md"));
    assert!(files[2].get("description").is_none());
    assert!(turns[1].get("deliverables").is_none());
    assert!(turns[2].get("deliverables").is_none());
}

#[test]
fn token_usage_zero_is_kept_and_negative_removes_metadata_on_repeated_end() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":20,"time":1,
          "data":{"turn":1}}},
        {"type":"event","event":{"type":"turn/end","seq":21,"time":2,
          "data":{"turn":1,"reason":{"kind":"completed"},
                  "mizarTokenUsage":{"totalTokens":0}}}},
        {"type":"event","event":{"type":"turn/start","seq":30,"time":3,
          "data":{"turn":2}}},
        {"type":"event","event":{"type":"turn/end","seq":31,"time":4,
          "data":{"turn":2,"reason":{"kind":"completed"},
                  "mizarBranchUnavailable":false}}},
        {"type":"event","event":{"type":"turn/start","seq":40,"time":5,
          "data":{"turn":3}}},
        {"type":"event","event":{"type":"turn/end","seq":41,"time":6,
          "data":{"turn":3,"reason":{"kind":"completed"},
                  "mizarTokenUsage":{"totalTokens":5},
                  "mizarBranchUnavailable":true,
                  "mizarDeliverables":[{"path":"a.md"}]}}},
        {"type":"event","event":{"type":"turn/end","seq":42,"time":7,
          "data":{"turn":3,"reason":{"kind":"completed"},
                  "mizarTokenUsage":{"totalTokens":-1}}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turns = array(&output);
    assert_eq!(turns.len(), 3);
    assert_eq!(
        get_i64(turns[0].get("tokenUsage").unwrap(), "totalTokens"),
        Some(0)
    );
    assert!(turns[1].get("tokenUsage").is_none());
    assert_eq!(
        turns[1]
            .get("branchUnavailable")
            .and_then(JsonValue::as_bool),
        Some(false)
    );
    // The second ending overwrites the first and clears every field it omits.
    let third = &turns[2];
    assert_eq!(get_i64(third, "endSeq"), Some(42));
    assert_date(third, "endedAt", ref_from_ms(7.0));
    assert!(third.get("tokenUsage").is_none());
    assert!(third.get("branchUnavailable").is_none());
    assert!(third.get("deliverables").is_none());
}

#[test]
fn turn_end_clears_earlier_metadata_when_repeated_without_it() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":1,"time":1,
          "data":{"turn":3}}},
        {"type":"event","event":{"type":"turn/end","seq":2,"time":2,
          "data":{"turn":3,"reason":{"kind":"completed"},
            "mizarTokenUsage":{"totalTokens":5},
            "mizarBranchUnavailable":true,
            "mizarDeliverables":[{"path":"a.md"}]}}},
        {"type":"event","event":{"type":"turn/end","seq":3,"time":3,
          "data":{"turn":3,"reason":{"kind":"aborted"}}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turn = &array(&output)[0];
    assert_eq!(array(&output).len(), 1);
    assert_eq!(get_i64(turn, "endSeq"), Some(3));
    assert_date(turn, "endedAt", ref_from_ms(3.0));
    assert_eq!(get_str(turn, "endedReason"), Some("aborted"));
    // Usage is only replaced when the ending carries a count; an omitted count
    // leaves the earlier value, while branch and deliverables are overwritten.
    assert_eq!(
        get_i64(turn.get("tokenUsage").unwrap(), "totalTokens"),
        Some(5)
    );
    assert!(turn.get("branchUnavailable").is_none());
    assert!(turn.get("deliverables").is_none());
    let steps = array(turn.get("steps").unwrap());
    assert_eq!(steps.len(), 1);
    assert_eq!(get_str(&steps[0], "kind"), Some("failure"));
    assert_eq!(get_str(&steps[0], "message"), Some("aborted"));
    assert_eq!(get_str(&steps[0], "id"), Some("seq-3"));
}

#[test]
fn step_markers_stand_in_for_start_position_and_clock() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"step/start","seq":805,"time":1791984786000,
          "data":{"turn":101,"step":1}}},
        {"type":"event","event":{"type":"step/start","seq":807,"time":1791984787000,
          "data":{"turn":101,"step":2}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(get_i64(turn, "turn"), Some(101));
    assert_eq!(get_i64(turn, "stepCount"), Some(2));
    assert!(array(turn.get("prompts").unwrap()).is_empty());
    assert!(array(turn.get("steps").unwrap()).is_empty());
    assert_eq!(get_i64(turn, "firstSeq"), Some(805));
    assert_date(turn, "startedAt", ref_from_ms(1_791_984_786_000.0));
    assert!(turn.get("endedAt").is_none());
}

#[test]
fn prompt_before_turn_start_is_claimed_by_that_turn() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"user/message","seq":1,"time":1000,
          "data":{"content":[{"type":"text","text":"anybody there?"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"turn/start","seq":2,"time":1100,
          "data":{"turn":1}}},
        {"type":"event","event":{"type":"step/start","seq":3,"time":1200,
          "data":{"turn":1,"step":1}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["seq-1"]);
    assert_eq!(get_i64(turn, "stepCount"), Some(1));
    assert_eq!(get_i64(turn, "firstSeq"), Some(2));
    assert!(turn.get("endedAt").is_none());
}

#[test]
fn prompt_written_after_turn_start_belongs_to_the_open_turn() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":92,"time":1791984785000,
          "data":{"turn":11}}},
        {"type":"event","event":{"type":"step/start","seq":94,"time":1791984785500,
          "data":{"turn":11,"step":1}}},
        {"type":"event","event":{"type":"user/message","seq":95,"time":1791984785600,
          "data":{"content":[{"type":"text","text":"请汇报当前状态"}],
                  "source":{"kind":"user","rpcId":"r-11"},"role":"user"}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(get_i64(turn, "turn"), Some(11));
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["seq-95"]);
    assert_eq!(get_i64(turn, "stepCount"), Some(1));
    assert_eq!(get_i64(turn, "firstSeq"), Some(92));
    assert!(turn.get("endedAt").is_none());
}

#[test]
fn prompt_naming_an_unseen_turn_waits_for_its_turn_start() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"user/message","seq":10,"time":1000,
          "data":{"turn":5,"content":[{"type":"text","text":"held"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"turn/start","seq":12,"time":1100,
          "data":{"turn":5}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    assert_eq!(get_i64(&turns[0], "turn"), Some(5));
    assert_eq!(ids(turns[0].get("prompts").unwrap()), vec!["seq-10"]);
    assert_eq!(get_i64(&turns[0], "firstSeq"), Some(12));
}

#[test]
fn orphan_notice_is_an_unnumbered_step_and_cut_page_notice_joins_the_answer() {
    let orphan = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":1,"time":1000,"data":{"turn":1}}},
        {"type":"event","event":{"type":"user/message","seq":2,"time":1100,
          "data":{"content":[{"type":"text","text":"go"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"assistant/message","seq":3,"time":1200,
          "data":{"turn":1,"message":{"role":"assistant",
            "content":[{"type":"text","text":"done"}]}}}},
        {"type":"event","event":{"type":"turn/end","seq":4,"time":1300,
          "data":{"turn":1,"reason":{"kind":"completed"}}}},
        {"type":"event","event":{"type":"notice","seq":5,"time":1400,
          "data":{"text":"Background subagent obage-1 finished"}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(orphan));
    let turns = array(&output);
    assert_eq!(turns.len(), 2);
    assert_eq!(array(turns[0].get("prompts").unwrap()).len(), 1);
    assert_eq!(array(turns[0].get("steps").unwrap()).len(), 1);
    let trailing = &turns[1];
    assert!(trailing.get("turn").is_none());
    assert!(trailing.get("lastTurn").is_none());
    assert!(array(trailing.get("prompts").unwrap()).is_empty());
    let steps = array(trailing.get("steps").unwrap());
    assert_eq!(steps.len(), 1);
    assert_eq!(get_str(&steps[0], "kind"), Some("notice"));
    assert_eq!(
        get_str(&steps[0], "text"),
        Some("Background subagent obage-1 finished")
    );

    let cut = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"user/message","seq":1,"time":1000,
          "data":{"content":[{"type":"text","text":"go"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"notice","seq":2,"time":1100,
          "data":{"text":"Background subagent obage-1 started"}}},
        {"type":"event","event":{"type":"assistant/message","seq":3,"time":1200,
          "data":{"turn":1,"message":{"role":"assistant",
            "content":[{"type":"text","text":"done"}]}}}}
      ]
    }"#;
    let cut_output = parse_result(conversation_turns_json(cut));
    let cut_turns = array(&cut_output);
    assert_eq!(cut_turns.len(), 1);
    let turn = &cut_turns[0];
    assert_eq!(array(turn.get("prompts").unwrap()).len(), 1);
    let steps = array(turn.get("steps").unwrap());
    assert_eq!(steps.len(), 2);
    assert_eq!(get_str(&steps[0], "kind"), Some("notice"));
    assert_eq!(get_str(&steps[1], "kind"), Some("assistant"));
    assert_eq!(get_i64(turn, "firstSeq"), Some(3));
}

#[test]
fn steer_and_notice_steps_stay_in_log_order_when_ordered_items_is_used() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":1,"time":1000,"data":{"turn":1}}},
        {"type":"event","event":{"type":"user/message","seq":2,"time":1100,
          "data":{"content":[{"type":"text","text":"first"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"assistant/message","seq":3,"time":1200,
          "data":{"turn":1,"message":{"role":"assistant",
            "content":[{"type":"text","text":"one"}]}}}},
        {"type":"event","event":{"type":"user/message","seq":4,"time":1300,
          "data":{"content":[{"type":"text","text":"second"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"assistant/message","seq":5,"time":1400,
          "data":{"turn":1,"message":{"role":"assistant",
            "content":[{"type":"text","text":"two"}]}}}},
        {"type":"event","event":{"type":"turn/end","seq":6,"time":1500,
          "data":{"turn":1,"reason":{"kind":"completed"}}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turns = array(&output);
    assert_eq!(array(turns[0].get("prompts").unwrap()).len(), 2);
    assert_eq!(array(turns[0].get("steps").unwrap()).len(), 2);

    let turn = ConversationTurn {
        turn: Some(1),
        last_turn: Some(1),
        prompts: vec![
            message_item("seq-2", MessageRole::User, "first", 2.0),
            message_item("seq-4", MessageRole::User, "second", 4.0),
        ],
        steps: vec![
            message_item("seq-3", MessageRole::Assistant, "one", 3.0),
            message_item("seq-5", MessageRole::Assistant, "two", 5.0),
        ],
        step_count: None,
        started_at: None,
        ended_at: None,
        ended_reason: None,
        end_inferred: None,
        first_seq: None,
        end_seq: None,
        token_usage: None,
        branch_unavailable: None,
        deliverables: None,
    };
    let ordered = turn.ordered_items();
    let texts: Vec<String> = ordered
        .iter()
        .map(|item| match item {
            ConversationItem::Message { text, .. } => text.clone(),
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(texts, vec!["first", "one", "second", "two"]);
}

#[test]
fn failure_cards_appear_only_when_the_turn_has_no_answer() {
    let failed = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":1,"time":1000,
          "data":{"turn":1}}},
        {"type":"event","event":{"type":"turn/end","seq":2,"time":4000,
          "data":{"turn":1,"reason":{"kind":"error","error":{"message":"no API key"}}}}}
      ]
    }"#;
    let failed_turns = parse_result(conversation_turns_json(failed));
    let turn = &array(&failed_turns)[0];
    assert_eq!(get_str(turn, "endedReason"), Some("error"));
    assert!(turn.get("stepCount").is_none());
    let steps = array(turn.get("steps").unwrap());
    assert_eq!(steps.len(), 1);
    assert_eq!(get_str(&steps[0], "kind"), Some("failure"));
    assert_eq!(get_str(&steps[0], "message"), Some("no API key"));
    assert_eq!(get_str(&steps[0], "id"), Some("seq-2"));

    let answered = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":1,"time":1000,
          "data":{"turn":1}}},
        {"type":"event","event":{"type":"assistant/message","seq":2,"time":1200,
          "data":{"turn":1,"step":1,"message":{"role":"assistant",
            "content":[{"type":"text","text":"I changed two files."}]}}}},
        {"type":"event","event":{"type":"turn/end","seq":3,"time":4000,
          "data":{"turn":1,"reason":{"kind":"aborted"}}}}
      ]
    }"#;
    let answered_turns = parse_result(conversation_turns_json(answered));
    let turn = &array(&answered_turns)[0];
    assert_eq!(get_str(turn, "endedReason"), Some("aborted"));
    let steps = array(turn.get("steps").unwrap());
    assert_eq!(steps.len(), 1);
    assert_eq!(get_str(&steps[0], "kind"), Some("assistant"));
    assert_eq!(get_str(&steps[0], "text"), Some("I changed two files."));
}

#[test]
fn failure_item_without_time_uses_distant_past_and_kind_fallback() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":1,"time":1000,
          "data":{"turn":1}}},
        {"type":"event","event":{"type":"turn/end","seq":2,
          "data":{"turn":1,"reason":{"kind":"blocked"}}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turn = &array(&output)[0];
    let steps = array(turn.get("steps").unwrap());
    assert_eq!(steps.len(), 1);
    assert_eq!(get_str(&steps[0], "kind"), Some("failure"));
    assert_eq!(get_str(&steps[0], "message"), Some("blocked"));
    assert_date(&steps[0], "at", -63_114_076_800.0);
}

#[test]
fn completion_and_unnumbered_dedup_are_scoped_to_one_turn() {
    let completed = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","seq":1,"time":1000,"data":{"turn":1}}},
        {"type":"event","event":{"type":"turn/end","seq":2,"time":4000,
          "data":{"turn":1,"reason":{"kind":"completed"}}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(completed));
    let turn = &array(&output)[0];
    assert!(array(turn.get("steps").unwrap()).is_empty());
    assert!(turn.get("endedReason").is_some());

    let unnumbered = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"turn/start","time":1000,"data":{"turn":1}}},
        {"type":"event","event":{"type":"user/message","time":1100,
          "data":{"content":[{"type":"text","text":"first turn"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"user/message","time":1150,
          "data":{"content":[{"type":"text","text":"first turn duplicate"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"turn/end","time":1200,
          "data":{"turn":1,"reason":{"kind":"completed"}}}},
        {"type":"event","event":{"type":"turn/start","time":2000,"data":{"turn":2}}},
        {"type":"event","event":{"type":"user/message","time":2100,
          "data":{"content":[{"type":"text","text":"second turn"}],"source":{"kind":"user"}}}},
        {"type":"event","event":{"type":"user/message","time":2101,
          "data":{"content":[{"type":"text","text":"second turn"}],"source":{"kind":"user"}}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(unnumbered));
    let turns = array(&output);
    assert_eq!(turns.len(), 2);
    assert!(turns.iter().all(|turn| {
        let prompts = array(turn.get("prompts").unwrap());
        prompts.len() == 1
    }));
    assert_eq!(
        get_str(&array(turns[0].get("prompts").unwrap())[0], "text"),
        Some("first turn")
    );
    assert_eq!(
        get_str(&array(turns[1].get("prompts").unwrap())[0], "text"),
        Some("second turn")
    );
}

#[test]
fn turns_keep_record_encounter_order_and_trailing_pending_prompt_group() {
    let result = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"assistant/message","seq":4,"time":200,
          "data":{"turn":2,"message":{"content":[{"type":"text","text":"two"}]}}}},
        {"type":"event","event":{"type":"turn/start","seq":1,"time":100,
          "data":{"turn":1}}},
        {"type":"event","event":{"type":"step/start","seq":2,"time":150,
          "data":{"turn":1,"step":1}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(result));
    let turns = array(&output);
    assert_eq!(turns.len(), 2);
    assert_eq!(get_i64(&turns[0], "turn"), Some(2));
    assert_eq!(get_i64(&turns[1], "turn"), Some(1));

    let trailing = r#"{
      "sessionId":"s1","records":[
        {"type":"event","event":{"type":"user/message","seq":1,"time":1000,
          "data":{"content":[{"type":"text","text":"anybody there?"}],"source":{"kind":"user"}}}}
      ]
    }"#;
    let output = parse_result(conversation_turns_json(trailing));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert!(turn.get("turn").is_none());
    assert!(turn.get("lastTurn").is_none());
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["seq-1"]);
    assert!(turn.get("startedAt").is_none());
    assert!(turn.get("stepCount").is_none());
    assert!(turn.get("firstSeq").is_none());
    // It survives a merge with no cached copy: unnumbered groups are real groups.
    let merged = parse_result(merge_turns_json(
        "[]",
        &conversation_turns_json(trailing).unwrap(),
        false,
    ));
    assert_eq!(array(&merged).len(), 1);
}

// ---------------------------------------------------------------------------
// Item merges
// ---------------------------------------------------------------------------

#[test]
fn merge_items_fresh_wins_and_same_millisecond_ties_break_by_seq() {
    let cached = r#"[
      {"id":"seq-12","kind":"assistant","text":"third","at":100},
      {"id":"seq-10","kind":"user","text":"first","at":100},
      {"id":"a","kind":"user","text":"old","at":100}
    ]"#;
    let fresh = r#"[
      {"id":"seq-11","kind":"assistant","text":"second","at":100},
      {"id":"a","kind":"user","text":"new","at":100}
    ]"#;
    let output = parse_result(merge_conversations_json(cached, fresh));
    assert_eq!(ids(&output), vec!["seq-10", "seq-11", "seq-12", "a"]);
    let a = array(&output)
        .iter()
        .find(|item| get_str(item, "id") == Some("a"))
        .unwrap();
    assert_eq!(get_str(a, "text"), Some("new"));
}

#[test]
fn merge_items_sorts_unpositioned_items_by_time_and_is_input_order_independent() {
    let cached = r#"[{"id":"unknown","kind":"user","text":"no position","at":2}]"#;
    let fresh = r#"[{"id":"seq-9","kind":"user","text":"positioned","at":1}]"#;
    let output = parse_result(merge_conversations_json(cached, fresh));
    assert_eq!(ids(&output), vec!["seq-9", "unknown"]);

    let items: Vec<serde_json::Value> = (0..20)
        .map(|index| {
            json!({
                "id": format!("seq-{index}"),
                "kind": "assistant",
                "text": format!("line {index}"),
                "at": 100
            })
        })
        .collect();
    let mut reversed = items.clone();
    reversed.reverse();
    let mut rotated = items.clone();
    rotated.rotate_left(7);
    let expected: Vec<String> = (0..20).map(|index| format!("seq-{index}")).collect();
    for _ in 0..10 {
        let output = parse_result(merge_conversations_json(
            &serde_json::Value::Array(reversed.clone()).to_string(),
            &serde_json::Value::Array(rotated.clone()).to_string(),
        ));
        assert_eq!(ids(&output), expected);
    }
}

#[test]
fn merge_unknown_echo_keeps_cached_and_fills_only_absent_ids() {
    let cached = r#"[
      {"id":"seq-1","kind":"user","text":"verified","at":1},
      {"id":"unknown-z","kind":"notice","text":"cached notice","at":3}
    ]"#;
    let fresh = r#"[
      {"id":"seq-1","kind":"user","text":"untrusted echo","at":1},
      {"id":"seq-2","kind":"assistant","text":"added","at":2},
      {"id":"seq-3","kind":"assistant","text":"first fresh copy","at":3},
      {"id":"seq-3","kind":"assistant","text":"second fresh copy","at":3}
    ]"#;
    let output = parse_result(merge_unknown_echo_json(cached, fresh));
    assert_eq!(ids(&output), vec!["seq-1", "seq-2", "seq-3", "unknown-z"]);
    let items = array(&output);
    assert_eq!(get_str(&items[0], "text"), Some("verified"));
    assert_eq!(get_str(&items[1], "text"), Some("added"));
    assert_eq!(get_str(&items[2], "text"), Some("first fresh copy"));
    assert_eq!(get_str(&items[3], "text"), Some("cached notice"));
}

// ---------------------------------------------------------------------------
// Turn merges and continuation chains
// ---------------------------------------------------------------------------

#[test]
fn merge_turns_partial_windows_union_items_and_take_durable_end_metadata() {
    let cached = json!([with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(
                        Some(78),
                        &[("seq-9628", "prompt", 100.0)],
                        &[("seq-9630", "old", 110.0)]
                    ),
                    "stepCount",
                    json!(5)
                ),
                "startedAt",
                json!(90.0)
            ),
            "firstSeq",
            json!(9625)
        ),
        "lastTurn",
        json!(78)
    )]);
    let fresh = json!([with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                with_field(
                                    with_field(
                                        turn_value(
                                            Some(78),
                                            &[],
                                            &[
                                                ("seq-9700", "new", 120.0),
                                                ("seq-9630", "fresh-step-text", 110.0)
                                            ],
                                        ),
                                        "stepCount",
                                        json!(7)
                                    ),
                                    "startedAt",
                                    json!(95.0)
                                ),
                                "endedAt",
                                json!(200.0)
                            ),
                            "endedReason",
                            json!("completed")
                        ),
                        "firstSeq",
                        json!(9640)
                    ),
                    "endSeq",
                    json!(1000)
                ),
                "tokenUsage",
                json!({"totalTokens": 42})
            ),
            "branchUnavailable",
            json!(false)
        ),
        "deliverables",
        json!([{"path": "docs/report.md", "description": "报告"}])
    )]);
    let output = parse_result(merge_turns_json(
        &cached.to_string(),
        &fresh.to_string(),
        false,
    ));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(get_i64(turn, "turn"), Some(78));
    assert_eq!(get_i64(turn, "lastTurn"), Some(78));
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["seq-9628"]);
    let steps = array(turn.get("steps").unwrap());
    assert_eq!(
        ids(turn.get("steps").unwrap()),
        vec!["seq-9630", "seq-9700"]
    );
    assert_eq!(get_str(&steps[0], "text"), Some("fresh-step-text"));
    assert_eq!(get_i64(turn, "stepCount"), Some(7));
    assert_date(turn, "startedAt", 90.0);
    assert_date(turn, "endedAt", 200.0);
    assert_eq!(get_str(turn, "endedReason"), Some("completed"));
    assert_eq!(get_i64(turn, "firstSeq"), Some(9625));
    assert_eq!(get_i64(turn, "endSeq"), Some(1000));
    assert_eq!(
        get_i64(turn.get("tokenUsage").unwrap(), "totalTokens"),
        Some(42)
    );
    assert_eq!(
        turn.get("branchUnavailable").and_then(JsonValue::as_bool),
        Some(false)
    );
    let deliverables = array(turn.get("deliverables").unwrap());
    assert_eq!(get_str(&deliverables[0], "path"), Some("docs/report.md"));
    assert_eq!(get_str(&deliverables[0], "description"), Some("报告"));
}

#[test]
fn merge_turns_older_or_partial_pages_cannot_un_end_or_erase_metadata() {
    let running = turn_value(Some(7), &[("seq-1", "go", 1.0)], &[]);
    let ended = with_field(
        with_field(
            with_field(running.clone(), "endedAt", json!(60.0)),
            "endedReason",
            json!("completed"),
        ),
        "startedAt",
        json!(1.0),
    );
    let cached = json!([ended]);
    let fresh = json!([running]);
    let output = parse_result(merge_turns_json(
        &cached.to_string(),
        &fresh.to_string(),
        false,
    ));
    let turn = &array(&output)[0];
    assert_eq!(get_f64(turn, "endedAt"), Some(60.0));
    assert_eq!(get_str(turn, "endedReason"), Some("completed"));

    let partial = with_field(
        turn_value(Some(7), &[("seq-1", "go", 1.0)], &[]),
        "stepCount",
        json!(3),
    );
    let newer = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                with_field(partial.clone(), "endedAt", json!(60.0)),
                                "endedReason",
                                json!("completed"),
                            ),
                            "endSeq",
                            json!(10),
                        ),
                        "tokenUsage",
                        json!({"totalTokens": 123}),
                    ),
                    "branchUnavailable",
                    json!(false),
                ),
                "deliverables",
                json!([{"path": "docs/a.md"}]),
            ),
            "stepCount",
            json!(4),
        ),
        "startedAt",
        json!(1.0),
    );
    let partial_repeat = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(7), &[("seq-1", "go", 1.0)], &[]),
                    "endedAt",
                    json!(60.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "lastTurn",
            json!(7),
        ),
        "endSeq",
        json!(10),
    );
    let output = parse_result(merge_turns_json(
        &json!([partial_repeat]).to_string(),
        &json!([newer]).to_string(),
        false,
    ));
    let turn = &array(&output)[0];
    assert_eq!(get_i64(turn, "endSeq"), Some(10));
    assert_eq!(
        get_i64(turn.get("tokenUsage").unwrap(), "totalTokens"),
        Some(123)
    );
    assert_eq!(
        turn.get("branchUnavailable").and_then(JsonValue::as_bool),
        Some(false)
    );
    assert_eq!(
        get_str(&array(turn.get("deliverables").unwrap())[0], "path"),
        Some("docs/a.md")
    );
    let _ = partial;
}

#[test]
fn merge_turns_preserving_known_items_lets_cached_item_text_win() {
    let cached = json!([with_field(
        turn_value(
            Some(7),
            &[("seq-10", "cached prompt", 10.0)],
            &[("seq-11", "cached answer", 11.0)]
        ),
        "stepCount",
        json!(1)
    )]);
    let fresh = json!([with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(
                            Some(7),
                            &[("seq-10", "fresh prompt", 10.0)],
                            &[("seq-12", "fresh new", 12.0)]
                        ),
                        "startedAt",
                        json!(5.0)
                    ),
                    "endedAt",
                    json!(20.0)
                ),
                "endedReason",
                json!("completed")
            ),
            "stepCount",
            json!(2)
        ),
        "lastTurn",
        json!(7)
    )]);
    let default_output = parse_result(merge_turns_json(
        &cached.to_string(),
        &fresh.to_string(),
        false,
    ));
    let turn = &array(&default_output)[0];
    assert_eq!(
        get_str(&array(turn.get("prompts").unwrap())[0], "text"),
        Some("fresh prompt")
    );
    assert_eq!(ids(turn.get("steps").unwrap()), vec!["seq-11", "seq-12"]);
    assert_date(turn, "startedAt", 5.0);
    assert_date(turn, "endedAt", 20.0);
    assert_eq!(get_str(turn, "endedReason"), Some("completed"));
    assert_eq!(get_i64(turn, "stepCount"), Some(2));

    let preserving = parse_result(merge_turns_json(
        &cached.to_string(),
        &fresh.to_string(),
        true,
    ));
    let turn = &array(&preserving)[0];
    assert_eq!(
        get_str(&array(turn.get("prompts").unwrap())[0], "text"),
        Some("cached prompt")
    );
    let steps = array(turn.get("steps").unwrap());
    assert_eq!(get_str(&steps[0], "text"), Some("cached answer"));
    assert_eq!(get_str(&steps[1], "text"), Some("fresh new"));
    assert_date(turn, "endedAt", 20.0);
    assert_eq!(get_str(turn, "endedReason"), Some("completed"));
}

#[test]
fn merge_turns_collapses_adjacent_continuations_and_adds_step_counts() {
    let asked = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                turn_value(
                                    Some(2),
                                    &[("seq-100", "go", 10.0)],
                                    &[("seq-101", "a", 11.0)],
                                ),
                                "stepCount",
                                json!(3),
                            ),
                            "startedAt",
                            json!(10.0),
                        ),
                        "endedAt",
                        json!(20.0),
                    ),
                    "endedReason",
                    json!("completed"),
                ),
                "firstSeq",
                json!(100),
            ),
            "lastTurn",
            json!(2),
        ),
        "deliverables",
        json!([{"path": "old.md"}]),
    );
    let carried = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            turn_value(
                                Some(3),
                                &[],
                                &[("seq-200", "b", 21.0), ("seq-201", "c", 22.0)],
                            ),
                            "stepCount",
                            json!(4),
                        ),
                        "startedAt",
                        json!(21.0),
                    ),
                    "endedAt",
                    json!(30.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "firstSeq",
            json!(200),
        ),
        "lastTurn",
        json!(3),
    );
    let end = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                turn_value(Some(4), &[], &[("seq-300", "d", 31.0)]),
                                "stepCount",
                                json!(5),
                            ),
                            "startedAt",
                            json!(31.0),
                        ),
                        "endedAt",
                        json!(40.0),
                    ),
                    "endedReason",
                    json!("completed"),
                ),
                "firstSeq",
                json!(300),
            ),
            "lastTurn",
            json!(4),
        ),
        "deliverables",
        json!([{"path": "final.md"}]),
    );
    let output = parse_result(merge_turns_json(
        "[]",
        &json!([asked, carried, end]).to_string(),
        false,
    ));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(get_i64(turn, "turn"), Some(2));
    assert_eq!(get_i64(turn, "lastTurn"), Some(4));
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["seq-100"]);
    assert_eq!(
        ids(turn.get("steps").unwrap()),
        vec!["seq-101", "seq-200", "seq-201", "seq-300"]
    );
    assert_eq!(get_i64(turn, "stepCount"), Some(12));
    assert_date(turn, "startedAt", 10.0);
    assert_date(turn, "endedAt", 40.0);
    assert_eq!(get_str(turn, "endedReason"), Some("completed"));
    assert_eq!(get_i64(turn, "firstSeq"), Some(100));
    assert_eq!(
        get_str(&array(turn.get("deliverables").unwrap())[0], "path"),
        Some("final.md")
    );
}

#[test]
fn merge_turns_continuation_failure_rules_and_non_adjacent_gap() {
    for kind in ["aborted", "blocked", "interrupted", "max-tokens", "error"] {
        let asked = with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(
                            Some(5),
                            &[("seq-10", "go", 10.0)],
                            &[("seq-11", "half", 11.0)],
                        ),
                        "startedAt",
                        json!(10.0),
                    ),
                    "endedAt",
                    json!(20.0),
                ),
                "endedReason",
                json!(kind),
            ),
            "lastTurn",
            json!(5),
        );
        let carried = with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(Some(6), &[], &[("seq-20", "rest", 21.0)]),
                        "startedAt",
                        json!(21.0),
                    ),
                    "endedAt",
                    json!(30.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "lastTurn",
            json!(6),
        );
        let output = parse_result(merge_turns_json(
            "[]",
            &json!([asked, carried]).to_string(),
            false,
        ));
        let turns = array(&output);
        assert_eq!(turns.len(), 1);
        assert_eq!(get_str(&turns[0], "endedReason"), Some(kind));
        assert_eq!(get_i64(&turns[0], "lastTurn"), Some(6));
    }

    let five = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(
                            Some(5),
                            &[("seq-1164", "five", 1164.0)],
                            &[("seq-1752", "step", 1752.0)],
                        ),
                        "startedAt",
                        json!(100.0),
                    ),
                    "endedAt",
                    json!(200.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "firstSeq",
            json!(1161),
        ),
        "lastTurn",
        json!(5),
    );
    let seven = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(Some(7), &[], &[("seq-3524", "gap", 3524.0)]),
                        "startedAt",
                        json!(400.0),
                    ),
                    "endedAt",
                    json!(500.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "firstSeq",
            json!(3524),
        ),
        "lastTurn",
        json!(7),
    );
    let output = parse_result(merge_turns_json(
        "[]",
        &json!([five, seven]).to_string(),
        false,
    ));
    let turns = array(&output);
    assert_eq!(turns.len(), 2);
    assert_eq!(get_i64(&turns[0], "turn"), Some(5));
    assert_eq!(get_i64(&turns[1], "turn"), Some(7));
    assert_eq!(ids(turns[1].get("steps").unwrap()), vec!["seq-3524"]);
}

#[test]
fn merge_turns_absorbed_inferred_continuation_and_running_footer_rules() {
    let asked = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                with_field(
                                    turn_value(
                                        Some(5),
                                        &[("seq-10", "go", 10.0)],
                                        &[("seq-11", "a", 11.0)],
                                    ),
                                    "startedAt",
                                    json!(10.0),
                                ),
                                "endedAt",
                                json!(20.0),
                            ),
                            "endedReason",
                            json!("completed"),
                        ),
                        "endSeq",
                        json!(10),
                    ),
                    "tokenUsage",
                    json!({"totalTokens": 100}),
                ),
                "branchUnavailable",
                json!(false),
            ),
            "lastTurn",
            json!(5),
        ),
        "firstSeq",
        json!(10),
    );
    let carried = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            turn_value(Some(6), &[], &[("seq-20", "b", 21.0)]),
                            "startedAt",
                            json!(21.0),
                        ),
                        "endedAt",
                        json!(30.0),
                    ),
                    "endInferred",
                    json!(true),
                ),
                "lastTurn",
                json!(6),
            ),
            "firstSeq",
            json!(20),
        ),
        "lastTurn",
        json!(6),
    );
    let output = parse_result(merge_turns_json(
        "[]",
        &json!([asked, carried]).to_string(),
        false,
    ));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(get_i64(turn, "turn"), Some(5));
    assert_eq!(get_i64(turn, "lastTurn"), Some(6));
    assert_date(turn, "endedAt", 30.0);
    assert_eq!(
        turn.get("endInferred").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(turn.get("endSeq").is_none());
    assert!(turn.get("tokenUsage").is_none());
    assert!(turn.get("branchUnavailable").is_none());

    // A running continuation cannot inherit its predecessor's footer boundary.
    let first = ConversationTurn {
        turn: Some(1),
        last_turn: Some(1),
        prompts: Vec::new(),
        steps: Vec::new(),
        step_count: None,
        started_at: Some(date(0.0)),
        ended_at: Some(date(10.0)),
        ended_reason: Some("completed".to_string()),
        end_inferred: None,
        first_seq: Some(1),
        end_seq: Some(10),
        token_usage: Some(TurnTokenUsage { total_tokens: 100 }),
        branch_unavailable: Some(false),
        deliverables: None,
    };
    let running = ConversationTurn {
        turn: Some(2),
        last_turn: Some(2),
        prompts: Vec::new(),
        steps: Vec::new(),
        step_count: None,
        started_at: Some(date(20.0)),
        ended_at: None,
        ended_reason: None,
        end_inferred: None,
        first_seq: Some(20),
        end_seq: None,
        token_usage: None,
        branch_unavailable: None,
        deliverables: None,
    };
    let combined = first.absorbing(&running);
    assert_eq!(combined.end_seq, None);
    assert_eq!(combined.token_usage, None);
    assert_eq!(combined.branch_unavailable, None);
    assert_eq!(combined.ended_at, None);
    assert!(combined.is_running());
    assert_eq!(combined.last_turn, Some(2));
    assert_eq!(combined.first_seq, Some(1));
}

#[test]
fn merge_turns_chain_last_turn_join_and_idempotence() {
    let asked = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(2), &[("seq-10", "go", 10.0)], &[("seq-11", "a", 11.0)]),
                    "endedAt",
                    json!(20.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "firstSeq",
            json!(10),
        ),
        "lastTurn",
        json!(2),
    );
    let carried = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(3), &[], &[("seq-20", "b", 20.0)]),
                    "endedAt",
                    json!(30.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "firstSeq",
            json!(20),
        ),
        "lastTurn",
        json!(3),
    );
    let chain = parse_result(merge_turns_json(
        "[]",
        &json!([asked, carried]).to_string(),
        false,
    ));
    assert_eq!(array(&chain).len(), 1);
    assert_eq!(get_i64(&array(&chain)[0], "lastTurn"), Some(3));

    let late = with_field(
        with_field(
            with_field(
                turn_value(
                    Some(3),
                    &[("seq-30", "more", 30.0)],
                    &[("seq-21", "c", 21.0)],
                ),
                "lastTurn",
                json!(3),
            ),
            "firstSeq",
            json!(30),
        ),
        "lastTurn",
        json!(3),
    );
    let merged = parse_result(merge_turns_json(
        &chain.to_string(),
        &json!([late.clone()]).to_string(),
        false,
    ));
    let turns = array(&merged);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(get_i64(turn, "turn"), Some(2));
    assert_eq!(get_i64(turn, "lastTurn"), Some(3));
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["seq-10", "seq-30"]);
    assert_eq!(
        ids(turn.get("steps").unwrap()),
        vec!["seq-11", "seq-20", "seq-21"]
    );

    let once = parse_result(merge_turns_json(
        "[]",
        &json!([asked, carried]).to_string(),
        false,
    ));
    let twice = parse_result(merge_turns_json(
        &once.to_string(),
        &json!([
            with_field(
                with_field(
                    with_field(
                        with_field(
                            turn_value(
                                Some(2),
                                &[("seq-10", "go", 10.0)],
                                &[("seq-11", "a", 11.0)]
                            ),
                            "endedAt",
                            json!(20.0)
                        ),
                        "endedReason",
                        json!("completed")
                    ),
                    "firstSeq",
                    json!(10)
                ),
                "lastTurn",
                json!(2)
            ),
            with_field(
                with_field(
                    with_field(
                        with_field(
                            turn_value(Some(3), &[], &[("seq-20", "b", 20.0)]),
                            "endedAt",
                            json!(30.0)
                        ),
                        "endedReason",
                        json!("completed")
                    ),
                    "firstSeq",
                    json!(20)
                ),
                "lastTurn",
                json!(3)
            )
        ])
        .to_string(),
        false,
    ));
    assert_eq!(array(&twice).len(), 1);
    assert_eq!(
        ids(array(&twice)[0].get("steps").unwrap()),
        ids(array(&once)[0].get("steps").unwrap())
    );
}

#[test]
fn collapse_continuations_json_folds_only_adjacent_promptless_turns() {
    let asked = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(Some(5), &[("seq-10", "go", 10.0)], &[("seq-11", "a", 11.0)]),
                        "startedAt",
                        json!(10.0),
                    ),
                    "endedAt",
                    json!(20.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "lastTurn",
            json!(5),
        ),
        "lastTurn",
        json!(5),
    );
    let carried = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(Some(6), &[], &[("seq-20", "b", 20.0)]),
                        "startedAt",
                        json!(21.0),
                    ),
                    "endedAt",
                    json!(30.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "lastTurn",
            json!(6),
        ),
        "lastTurn",
        json!(6),
    );
    let output = parse_result(collapse_continuations_json(
        &json!([asked, carried]).to_string(),
    ));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    assert_eq!(get_i64(&turns[0], "turn"), Some(5));
    assert_eq!(get_i64(&turns[0], "lastTurn"), Some(6));
    assert_eq!(
        ids(turns[0].get("steps").unwrap()),
        vec!["seq-11", "seq-20"]
    );
    assert_date(&turns[0], "endedAt", 30.0);

    let gap = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(Some(5), &[("seq-10", "go", 10.0)], &[]),
                        "lastTurn",
                        json!(5),
                    ),
                    "lastTurn",
                    json!(5),
                ),
                "lastTurn",
                json!(5),
            ),
            "lastTurn",
            json!(5),
        ),
        "lastTurn",
        json!(5),
    );
    let seven = with_field(
        with_field(
            with_field(
                turn_value(Some(7), &[], &[("seq-70", "gap", 70.0)]),
                "lastTurn",
                json!(7),
            ),
            "lastTurn",
            json!(7),
        ),
        "lastTurn",
        json!(7),
    );
    let output = parse_result(collapse_continuations_json(
        &json!([gap, seven]).to_string(),
    ));
    assert_eq!(array(&output).len(), 2);
}

#[test]
fn lone_turn_end_signoff_is_end_only_dropped_or_joins_turn_and_chain() {
    let signoff = r#"{
      "sessionId":"s-stale","records":[
        {"type":"event","event":{"type":"turn/end","seq":1100,"time":1180000,
          "data":{"turn":11,"reason":{"kind":"completed"}}}}
      ]
    }"#;
    let page_turns = conversation_turns_json(signoff).unwrap();
    let output = parse_result(conversation_turns_json(signoff));
    let turns = array(&output);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(get_i64(turn, "turn"), Some(11));
    assert_eq!(get_i64(turn, "lastTurn"), Some(11));
    assert!(array(turn.get("prompts").unwrap()).is_empty());
    assert!(array(turn.get("steps").unwrap()).is_empty());
    assert!(turn.get("startedAt").is_none());
    assert_date(turn, "endedAt", ref_from_ms(1_180_000.0));
    assert_eq!(get_str(turn, "endedReason"), Some("completed"));
    assert_eq!(get_i64(turn, "firstSeq"), Some(1100));
    assert_eq!(get_i64(turn, "endSeq"), Some(1100));
    // Alone it is not a row the operator can read.
    let dropped = parse_result(merge_turns_json("[]", &page_turns, false));
    assert!(array(&dropped).is_empty());

    let cached = json!([{
        "turn": 11,
        "lastTurn": 11,
        "prompts": [item_value("prompt-11", "user", "second", 1020.0)],
        "steps": [],
        "stepCount": 1,
        "startedAt": 1020.0,
        "firstSeq": 1020
    }]);
    let aborted = r#"{
      "sessionId":"s-stale","records":[
        {"type":"event","event":{"type":"turn/end","seq":1200,"time":1190000,
          "data":{"turn":11,"reason":{"kind":"aborted",
            "error":{"message":"the operator cancelled it"}}}}}
      ]
    }"#;
    let fresh = conversation_turns_json(aborted).unwrap();
    let merged = parse_result(merge_turns_json(&cached.to_string(), &fresh, false));
    let turns = array(&merged);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_date(turn, "endedAt", ref_from_ms(1_190_000.0));
    assert_eq!(get_str(turn, "endedReason"), Some("aborted"));
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["prompt-11"]);
    let steps = array(turn.get("steps").unwrap());
    assert_eq!(steps.len(), 1);
    assert_eq!(get_str(&steps[0], "kind"), Some("failure"));
    assert_eq!(
        get_str(&steps[0], "message"),
        Some("the operator cancelled it")
    );

    // An ending naming a folded chain's last continuation ends the chain.
    let asked = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(
                            Some(10),
                            &[("prompt-10", "go", 100.0)],
                            &[("answer-10", "a", 110.0)],
                        ),
                        "startedAt",
                        json!(100.0),
                    ),
                    "endedAt",
                    json!(110.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "lastTurn",
            json!(10),
        ),
        "lastTurn",
        json!(10),
    );
    let carried = with_field(
        with_field(
            with_field(
                with_field(turn_value(Some(11), &[], &[]), "startedAt", json!(111.0)),
                "lastTurn",
                json!(11),
            ),
            "lastTurn",
            json!(11),
        ),
        "lastTurn",
        json!(11),
    );
    let chain = parse_result(merge_turns_json(
        "[]",
        &json!([asked, carried]).to_string(),
        false,
    ));
    let turns = array(&chain);
    assert_eq!(turns.len(), 1);
    assert_eq!(get_i64(&turns[0], "turn"), Some(10));
    assert_eq!(get_i64(&turns[0], "lastTurn"), Some(11));
    assert!(turns[0].get("endedAt").is_none());
    let chain_end = r#"{
      "sessionId":"s-chain","records":[
        {"type":"event","event":{"type":"turn/end","seq":1200,"time":1190000,
          "data":{"turn":11,"reason":{"kind":"completed"}}}}
      ]
    }"#;
    let ending = conversation_turns_json(chain_end).unwrap();
    let merged = parse_result(merge_turns_json(&chain.to_string(), &ending, false));
    let turns = array(&merged);
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(get_i64(turn, "turn"), Some(10));
    assert_eq!(get_i64(turn, "lastTurn"), Some(11));
    assert_date(turn, "endedAt", ref_from_ms(1_190_000.0));
    assert_eq!(get_str(turn, "endedReason"), Some("completed"));
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["prompt-10"]);
}

#[test]
fn merge_turns_repairs_an_overfolded_chain_and_returns_owned_steps() {
    let chain = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                with_field(
                                    with_field(
                                        with_field(
                                            with_field(
                                                turn_value(
                                                    Some(5),
                                                    &[("seq-1164", "go", 1164.0)],
                                                    &[
                                                        ("seq-1752", "a", 1752.0),
                                                        ("seq-2685", "b", 2685.0),
                                                        ("seq-3524", "c", 3524.0),
                                                    ],
                                                ),
                                                "stepCount",
                                                json!(2),
                                            ),
                                            "startedAt",
                                            json!(100.0),
                                        ),
                                        "endedAt",
                                        json!(300.0),
                                    ),
                                    "endedReason",
                                    json!("completed"),
                                ),
                                "firstSeq",
                                json!(1161),
                            ),
                            "lastTurn",
                            json!(7),
                        ),
                        "endSeq",
                        json!(2688),
                    ),
                    "tokenUsage",
                    json!({"totalTokens": 62750712}),
                ),
                "deliverables",
                json!([{"path": "docs/a.md"}]),
            ),
            "branchUnavailable",
            json!(true),
        ),
        "lastTurn",
        json!(7),
    );
    let six = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                with_field(
                                    turn_value(
                                        Some(6),
                                        &[("seq-1759", "six", 1759.0)],
                                        &[("seq-2685", "b", 2685.0)],
                                    ),
                                    "startedAt",
                                    json!(200.0),
                                ),
                                "endedAt",
                                json!(300.0),
                            ),
                            "endedReason",
                            json!("completed"),
                        ),
                        "firstSeq",
                        json!(1756),
                    ),
                    "endSeq",
                    json!(2688),
                ),
                "tokenUsage",
                json!({"totalTokens": 62750712}),
            ),
            "lastTurn",
            json!(6),
        ),
        "lastTurn",
        json!(6),
    );
    let seven = with_field(
        with_field(
            with_field(
                turn_value(Some(7), &[("seq-2693", "seven", 2690.0)], &[]),
                "startedAt",
                json!(400.0),
            ),
            "firstSeq",
            json!(2690),
        ),
        "lastTurn",
        json!(7),
    );
    let input = json!([chain, six, seven]);
    let output = parse_result(repairing_overfolded_chains_json(&input.to_string()));
    let turns = array(&output);
    assert_eq!(turns.len(), 3);
    let five = &turns[0];
    assert_eq!(get_i64(five, "turn"), Some(5));
    assert_eq!(get_i64(five, "lastTurn"), Some(5));
    assert_eq!(ids(five.get("prompts").unwrap()), vec!["seq-1164"]);
    assert_eq!(ids(five.get("steps").unwrap()), vec!["seq-1752"]);
    assert!(five.get("stepCount").is_none());
    assert_eq!(
        five.get("endInferred").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(five.get("endedReason").is_none());
    assert!(five.get("endSeq").is_none());
    assert!(five.get("tokenUsage").is_none());
    assert!(five.get("branchUnavailable").is_none());
    assert!(five.get("deliverables").is_none());
    assert_date(five, "endedAt", 200.0);
    assert_eq!(get_i64(&turns[1], "turn"), Some(6));
    assert_eq!(get_i64(&turns[2], "turn"), Some(7));
    let repaired_again = parse_result(repairing_overfolded_chains_json(&output.to_string()));
    assert_eq!(repaired_again, output);
}

#[test]
fn merge_turns_ending_repairs_newest_run_and_overfolded_chain() {
    let chain = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                with_field(
                                    with_field(
                                        with_field(
                                            turn_value(
                                                Some(5),
                                                &[("seq-1164", "go", 1164.0)],
                                                &[
                                                    ("seq-1752", "a", 1752.0),
                                                    ("seq-2685", "b", 2685.0),
                                                    ("seq-3524", "c", 3524.0),
                                                ],
                                            ),
                                            "stepCount",
                                            json!(2),
                                        ),
                                        "startedAt",
                                        json!(100.0),
                                    ),
                                    "endedAt",
                                    json!(300.0),
                                ),
                                "endedReason",
                                json!("completed"),
                            ),
                            "firstSeq",
                            json!(1161),
                        ),
                        "lastTurn",
                        json!(7),
                    ),
                    "endSeq",
                    json!(2688),
                ),
                "tokenUsage",
                json!({"totalTokens": 62750712}),
            ),
            "lastTurn",
            json!(7),
        ),
        "lastTurn",
        json!(7),
    );
    let six = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                turn_value(
                                    Some(6),
                                    &[("seq-1759", "six", 1759.0)],
                                    &[("seq-2685", "b", 2685.0)],
                                ),
                                "startedAt",
                                json!(200.0),
                            ),
                            "endedAt",
                            json!(300.0),
                        ),
                        "endedReason",
                        json!("completed"),
                    ),
                    "firstSeq",
                    json!(1756),
                ),
                "lastTurn",
                json!(6),
            ),
            "lastTurn",
            json!(6),
        ),
        "lastTurn",
        json!(6),
    );
    let seven = with_field(
        with_field(
            with_field(
                turn_value(Some(7), &[("seq-2693", "seven", 2690.0)], &[]),
                "startedAt",
                json!(400.0),
            ),
            "firstSeq",
            json!(2690),
        ),
        "lastTurn",
        json!(7),
    );
    let fresh_seven = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                with_field(
                                    turn_value(Some(7), &[], &[("seq-3524", "c", 3524.0)]),
                                    "startedAt",
                                    json!(500.0),
                                ),
                                "endedAt",
                                json!(600.0),
                            ),
                            "endedReason",
                            json!("completed"),
                        ),
                        "firstSeq",
                        json!(3524),
                    ),
                    "endSeq",
                    json!(600),
                ),
                "lastTurn",
                json!(7),
            ),
            "lastTurn",
            json!(7),
        ),
        "lastTurn",
        json!(7),
    );
    let output = parse_result(merge_turns_json(
        &json!([chain, six, seven]).to_string(),
        &json!([fresh_seven]).to_string(),
        false,
    ));
    let turns = array(&output);
    assert_eq!(turns.len(), 3);
    assert_eq!(get_i64(&turns[0], "turn"), Some(5));
    assert_eq!(ids(turns[0].get("steps").unwrap()), vec!["seq-1752"]);
    assert_eq!(
        turns[0].get("endInferred").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert_eq!(get_i64(&turns[1], "turn"), Some(6));
    assert_eq!(get_i64(&turns[2], "turn"), Some(7));
    assert_date(&turns[2], "endedAt", 600.0);
    assert_eq!(get_str(&turns[2], "endedReason"), Some("completed"));
    assert_eq!(ids(turns[2].get("steps").unwrap()), vec!["seq-3524"]);
    assert!(turns[2].get("endedAt").is_some());
}

// ---------------------------------------------------------------------------
// Stranded prompts and ordering edge cases
// ---------------------------------------------------------------------------

#[test]
fn stranded_prompt_is_reclaimed_by_adjacent_turn_or_holding_open_turn() {
    let stranded = turn_value(None, &[("seq-9628", "edge", 9628.0)], &[]);
    let turn78 = with_field(
        with_field(
            turn_value(
                Some(78),
                &[],
                &[("seq-9630", "a", 9630.0), ("seq-9631", "b", 9631.0)],
            ),
            "firstSeq",
            json!(9630),
        ),
        "lastTurn",
        json!(78),
    );
    let turn79 = with_field(
        with_field(
            turn_value(
                Some(79),
                &[("seq-9800", "next", 9800.0)],
                &[("seq-9801", "done", 9801.0)],
            ),
            "firstSeq",
            json!(9800),
        ),
        "lastTurn",
        json!(79),
    );
    let merged = parse_result(merge_turns_json(
        &json!([stranded, turn78]).to_string(),
        &json!([turn79]).to_string(),
        false,
    ));
    let turns = array(&merged);
    assert_eq!(turns.len(), 2);
    assert_eq!(get_i64(&turns[0], "turn"), Some(78));
    assert_eq!(get_i64(&turns[1], "turn"), Some(79));
    assert_eq!(ids(turns[0].get("prompts").unwrap()), vec!["seq-9628"]);

    let running = with_field(
        with_field(
            with_field(turn_value(Some(12), &[], &[]), "stepCount", json!(1)),
            "startedAt",
            json!(800.0),
        ),
        "firstSeq",
        json!(900),
    );
    let prompt = turn_value(None, &[("seq-902", "carry on then", 902.0)], &[]);
    let merged = parse_result(merge_turns_json(
        &json!([running]).to_string(),
        &json!([prompt]).to_string(),
        false,
    ));
    let turns = array(&merged);
    assert_eq!(turns.len(), 1);
    assert_eq!(get_i64(&turns[0], "turn"), Some(12));
    assert!(turns[0].get("endedAt").is_none());
    assert_eq!(ids(turns[0].get("prompts").unwrap()), vec!["seq-902"]);

    // Two unnumbered prompt groups stay distinct.
    let first = turn_value(None, &[("seq-10", "ten", 10.0)], &[]);
    let second = turn_value(None, &[("seq-20", "twenty", 20.0)], &[]);
    let merged = parse_result(merge_turns_json(
        "[]",
        &json!([second, first]).to_string(),
        false,
    ));
    let turns = array(&merged);
    assert_eq!(turns.len(), 2);
    let all_prompts: Vec<&str> = turns
        .iter()
        .flat_map(|turn| array(turn.get("prompts").unwrap()))
        .map(|item| get_str(item, "id").unwrap())
        .collect();
    assert_eq!(all_prompts, vec!["seq-10", "seq-20"]);
}

#[test]
fn stale_group_does_not_duplicate_prompt_already_claimed_by_turn() {
    let page = r#"{
      "sessionId":"s-live","records":[
        {"type":"event","event":{"type":"turn/start","seq":92,"time":1,"data":{"turn":11}}},
        {"type":"event","event":{"type":"step/start","seq":94,"time":2,"data":{"turn":11,"step":1}}},
        {"type":"event","event":{"type":"user/message","seq":95,"time":3,
          "data":{"content":[{"type":"text","text":"请汇报当前状态"}],
                  "source":{"kind":"user"},"role":"user"}}}
      ]
    }"#;
    let fresh = conversation_turns_json(page).unwrap();
    let item = json!({
        "id": "seq-95", "kind": "user", "text": "请汇报当前状态", "at": 3
    });
    let stale = with_field(turn_value(None, &[], &[]), "prompts", json!([item]));
    let merged = parse_result(merge_turns_json(&json!([stale]).to_string(), &fresh, false));
    let turns = array(&merged);
    assert_eq!(turns.len(), 1);
    assert_eq!(get_i64(&turns[0], "turn"), Some(11));
    assert_eq!(ids(turns[0].get("prompts").unwrap()), vec!["seq-95"]);
}

#[test]
fn reclaim_rebuild_drops_footer_metadata_from_unnumbered_prompt_groups() {
    let input = json!([{
        "prompts": [item_value("seq-5", "user", "edge", 50.0)],
        "steps": [item_value("seq-6", "assistant", "answer", 60.0)],
        "stepCount": 1,
        "startedAt": 40.0,
        "endedAt": 70.0,
        "endedReason": "completed",
        "firstSeq": 4,
        "endInferred": true,
        "lastTurn": 3,
        "endSeq": 9,
        "tokenUsage": {"totalTokens": 5},
        "branchUnavailable": true,
        "deliverables": [{"path": "a.md"}]
    }]);
    let output = parse_result(reclaim_stranded_prompts_json(&input.to_string()));
    let turn = &array(&output)[0];
    assert!(turn.get("turn").is_none());
    assert_eq!(get_i64(turn, "lastTurn"), Some(3));
    assert_eq!(ids(turn.get("prompts").unwrap()), vec!["seq-5"]);
    assert_eq!(get_i64(turn, "stepCount"), Some(1));
    assert_date(turn, "startedAt", 40.0);
    assert_date(turn, "endedAt", 70.0);
    assert_eq!(get_str(turn, "endedReason"), Some("completed"));
    assert_eq!(get_i64(turn, "firstSeq"), Some(4));
    assert_eq!(
        turn.get("endInferred").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(turn.get("endSeq").is_none());
    assert!(turn.get("tokenUsage").is_none());
    assert!(turn.get("branchUnavailable").is_none());
    assert!(turn.get("deliverables").is_none());
}

#[test]
fn unnumbered_groups_sort_by_position_and_unnumbered_sorts_last() {
    let late = with_field(
        with_field(
            turn_value(
                Some(5),
                &[("seq-50", "late", 50.0)],
                &[("seq-51", "step", 51.0)],
            ),
            "firstSeq",
            json!(50),
        ),
        "lastTurn",
        json!(5),
    );
    let early = turn_value(None, &[("seq-10", "early", 10.0)], &[]);
    let merged = parse_result(merge_turns_json(
        "[]",
        &json!([late, early]).to_string(),
        false,
    ));
    let turns = array(&merged);
    assert_eq!(ids(turns[0].get("prompts").unwrap()), vec!["seq-10"]);

    let numbered = turn_value(Some(1), &[], &[("t1", "one", 1.0)]);
    let loose = turn_value(None, &[], &[("t-1", "loose", 0.0)]);
    let merged = parse_result(merge_turns_json(
        &json!([numbered]).to_string(),
        &json!([loose]).to_string(),
        false,
    ));
    let turns = array(&merged);
    assert_eq!(turns.len(), 2);
    assert_eq!(get_i64(&turns[0], "turn"), Some(1));
    assert!(turns[1].get("turn").is_none());
}

// ---------------------------------------------------------------------------
// Stale runs and confirmed settling
// ---------------------------------------------------------------------------

fn reported_shape() -> (serde_json::Value, serde_json::Value) {
    let t10 = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            turn_value(
                                Some(10),
                                &[("prompt-10", "first", 1000.0)],
                                &[("answer-10", "a", 1010.0)],
                            ),
                            "stepCount",
                            json!(2),
                        ),
                        "startedAt",
                        json!(1000.0),
                    ),
                    "endedAt",
                    json!(1010.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "firstSeq",
            json!(1000),
        ),
        "lastTurn",
        json!(10),
    );
    let t11 = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(Some(11), &[("prompt-11", "second", 1020.0)], &[]),
                        "stepCount",
                        json!(1),
                    ),
                    "startedAt",
                    json!(1020.0),
                ),
                "firstSeq",
                json!(1100),
            ),
            "lastTurn",
            json!(11),
        ),
        "lastTurn",
        json!(11),
    );
    let cached = json!([t10, t11]);

    let t12 = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            with_field(
                                turn_value(Some(12), &[("prompt-12", "third", 1200.0)], &[]),
                                "stepCount",
                                json!(1),
                            ),
                            "startedAt",
                            json!(1200.0),
                        ),
                        "endedAt",
                        json!(1210.0),
                    ),
                    "endedReason",
                    json!("completed"),
                ),
                "firstSeq",
                json!(1200),
            ),
            "lastTurn",
            json!(12),
        ),
        "lastTurn",
        json!(12),
    );
    let t13 = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(turn_value(Some(13), &[], &[]), "stepCount", json!(0)),
                        "startedAt",
                        json!(1220.0),
                    ),
                    "endedAt",
                    json!(1230.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "firstSeq",
            json!(1220),
        ),
        "lastTurn",
        json!(13),
    );
    let fresh = json!([t12, t13]);
    (cached, fresh)
}

#[test]
fn stale_running_turn_detects_and_settles_reported_shape() {
    let (cached, fresh) = reported_shape();
    let merged = parse_result(merge_turns_json(
        &cached.to_string(),
        &fresh.to_string(),
        false,
    ));
    let stale = parse_result(stale_running_turn_json(&merged.to_string()));
    assert_eq!(get_i64(stale.get("turn").unwrap(), "turn"), Some(11));
    assert_eq!(get_i64(&stale, "beforeSeq"), Some(1200));

    let settled = parse_result(settling_stale_runs_json(&merged.to_string()));
    let turns = array(&settled);
    let repaired = turns
        .iter()
        .find(|turn| get_i64(turn, "turn") == Some(11))
        .unwrap();
    assert!(repaired.get("endedAt").is_some());
    assert_date(repaired, "endedAt", 1200.0);
    assert_eq!(
        repaired.get("endInferred").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(repaired.get("endedReason").is_none());
    let inferred_ids: Vec<i64> = turns
        .iter()
        .filter(|turn| turn.get("endInferred").and_then(JsonValue::as_bool) == Some(true))
        .map(|turn| get_i64(turn, "turn").unwrap())
        .collect();
    assert_eq!(inferred_ids, vec![11]);
    let none = parse_result(stale_running_turn_json(&settled.to_string()));
    assert!(none.get("turn").unwrap() == &JsonValue::Null);
    assert_eq!(none.get("beforeSeq"), Some(&JsonValue::Null));
    let twice = parse_result(settling_stale_runs_json(&settled.to_string()));
    assert_eq!(twice, settled);
}

#[test]
fn stale_and_confirmed_settling_edge_cases() {
    // Genuinely running newest turn is untouched.
    let done = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(
                            Some(1),
                            &[("prompt-1", "go", 100.0)],
                            &[("answer-1", "a", 110.0)],
                        ),
                        "startedAt",
                        json!(100.0),
                    ),
                    "endedAt",
                    json!(110.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "firstSeq",
            json!(100),
        ),
        "lastTurn",
        json!(1),
    );
    let running = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(2), &[("prompt-2", "again", 120.0)], &[]),
                    "startedAt",
                    json!(120.0),
                ),
                "firstSeq",
                json!(120),
            ),
            "lastTurn",
            json!(2),
        ),
        "lastTurn",
        json!(2),
    );
    let running_only = json!([done, running]);
    let stale = parse_result(stale_running_turn_json(&running_only.to_string()));
    assert_eq!(stale.get("turn"), Some(&JsonValue::Null));
    let unchanged = parse_result(settling_stale_runs_json(&running_only.to_string()));
    assert_eq!(unchanged, parse(&running_only.to_string()));

    // Later is decided by turn number, not array position.
    let newest = with_field(
        with_field(turn_value(Some(9), &[], &[]), "startedAt", json!(200.0)),
        "lastTurn",
        json!(9),
    );
    let older = with_field(
        with_field(
            with_field(turn_value(Some(8), &[], &[]), "endedAt", json!(150.0)),
            "endedReason",
            json!("completed"),
        ),
        "lastTurn",
        json!(8),
    );
    let output = parse_result(settling_stale_runs_json(
        &json!([newest, older]).to_string(),
    ));
    let turns = array(&output);
    assert_eq!(get_i64(&turns[0], "turn"), Some(9));
    assert!(turns[0].get("endedAt").is_none());

    // Unnumbered groups are not evidence a run ended.
    let five = with_field(
        with_field(
            with_field(turn_value(Some(5), &[], &[]), "startedAt", json!(100.0)),
            "lastTurn",
            json!(5),
        ),
        "lastTurn",
        json!(5),
    );
    let stranded = turn_value(None, &[("seq-999", "edge", 999.0)], &[]);
    let stale = parse_result(stale_running_turn_json(
        &json!([five, stranded]).to_string(),
    ));
    assert_eq!(stale.get("turn"), Some(&JsonValue::Null));

    // Two stale runs are both settled, and a missing position gives null beforeSeq.
    let t1 = with_field(
        with_field(
            with_field(turn_value(Some(1), &[], &[]), "startedAt", json!(100.0)),
            "firstSeq",
            json!(100),
        ),
        "lastTurn",
        json!(1),
    );
    let t2 = with_field(
        with_field(
            with_field(turn_value(Some(2), &[], &[]), "startedAt", json!(200.0)),
            "firstSeq",
            json!(200),
        ),
        "lastTurn",
        json!(2),
    );
    let t3 = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(3), &[], &[("answer-3", "done", 310.0)]),
                    "startedAt",
                    json!(300.0),
                ),
                "endedAt",
                json!(310.0),
            ),
            "endedReason",
            json!("completed"),
        ),
        "lastTurn",
        json!(3),
    );
    let settled = parse_result(settling_stale_runs_json(&json!([t1, t2, t3]).to_string()));
    let turns = array(&settled);
    assert_eq!(turns.len(), 3);
    assert_eq!(get_i64(&turns[0], "turn"), Some(1));
    assert_date(&turns[0], "endedAt", 200.0);
    assert_eq!(
        turns[0].get("endInferred").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert_eq!(get_i64(&turns[1], "turn"), Some(2));
    assert_date(&turns[1], "endedAt", 300.0);
    assert!(turns[2].get("endInferred").is_none());

    // No later position known: beforeSeq is null, settling still works.
    let stale = with_field(
        with_field(
            with_field(
                turn_value(Some(4), &[("p", "go", 1.0)], &[]),
                "startedAt",
                json!(1.0),
            ),
            "lastTurn",
            json!(4),
        ),
        "lastTurn",
        json!(4),
    );
    let later = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(5), &[], &[("s", "done", 2.0)]),
                    "endedAt",
                    json!(2.0),
                ),
                "endedReason",
                json!("completed"),
            ),
            "lastTurn",
            json!(5),
        ),
        "lastTurn",
        json!(5),
    );
    let found = parse_result(stale_running_turn_json(&json!([stale, later]).to_string()));
    assert_eq!(get_i64(found.get("turn").unwrap(), "turn"), Some(4));
    assert_eq!(found.get("beforeSeq"), Some(&JsonValue::Null));
}

#[test]
fn settling_uses_next_turn_start_or_current_item_bound() {
    // Next turn has no start and no items: current's latest item bounds the end.
    let stale = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(4), &[("seq-1", "go", 50.0)], &[]),
                    "startedAt",
                    json!(20.0),
                ),
                "lastTurn",
                json!(4),
            ),
            "firstSeq",
            json!(1),
        ),
        "lastTurn",
        json!(4),
    );
    let later = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(turn_value(Some(5), &[], &[]), "endedAt", json!(200.0)),
                    "endedReason",
                    json!("completed"),
                ),
                "lastTurn",
                json!(5),
            ),
            "lastTurn",
            json!(5),
        ),
        "lastTurn",
        json!(5),
    );
    let settled = parse_result(settling_stale_runs_json(&json!([stale, later]).to_string()));
    let turns = array(&settled);
    assert_date(&turns[0], "endedAt", 50.0);
    assert_eq!(
        turns[0].get("endInferred").and_then(JsonValue::as_bool),
        Some(true)
    );
}

#[test]
fn merge_turns_recorded_end_replaces_inferred_and_partial_keeps_settled_end() {
    let inferred = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(11), &[("prompt-11", "second", 1020.0)], &[]),
                    "startedAt",
                    json!(1020.0),
                ),
                "endedAt",
                json!(1200.0),
            ),
            "endInferred",
            json!(true),
        ),
        "lastTurn",
        json!(11),
    );
    let recorded = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        turn_value(Some(11), &[("prompt-11", "second", 1020.0)], &[]),
                        "startedAt",
                        json!(1020.0),
                    ),
                    "endedAt",
                    json!(1080.0),
                ),
                "endedReason",
                json!("aborted"),
            ),
            "endInferred",
            json!(false),
        ),
        "lastTurn",
        json!(11),
    );
    let later = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(12), &[("prompt-12", "third", 1200.0)], &[]),
                    "startedAt",
                    json!(1200.0),
                ),
                "endedAt",
                json!(1210.0),
            ),
            "endedReason",
            json!("completed"),
        ),
        "lastTurn",
        json!(12),
    );
    for (cached, fresh) in [
        (json!([inferred.clone()]), json!([recorded.clone()])),
        (json!([recorded.clone()]), json!([inferred.clone()])),
    ] {
        let merged = parse_result(merge_turns_json(
            &cached.to_string(),
            &fresh.to_string(),
            false,
        ));
        let turn = &array(&merged)[0];
        assert_date(turn, "endedAt", 1080.0);
        assert_eq!(get_str(turn, "endedReason"), Some("aborted"));
        assert!(
            turn.get("endInferred").is_none()
                || turn.get("endInferred").and_then(JsonValue::as_bool) == Some(false)
        );
        let settled_input = format!("[{}, {}]", array(&merged)[0].to_json(), later);
        let settled = parse_result(settling_stale_runs_json(&settled_input));
        let fixed = array(&settled)
            .iter()
            .find(|turn| get_i64(turn, "turn") == Some(11))
            .unwrap()
            .clone();
        assert_date(&fixed, "endedAt", 1080.0);
        assert_eq!(get_str(&fixed, "endedReason"), Some("aborted"));
    }

    let partial = with_field(
        with_field(
            with_field(
                turn_value(Some(11), &[("prompt-11", "second", 1020.0)], &[]),
                "startedAt",
                json!(1020.0),
            ),
            "lastTurn",
            json!(11),
        ),
        "lastTurn",
        json!(11),
    );
    let merged = parse_result(merge_turns_json(
        &json!([inferred]).to_string(),
        &json!([partial]).to_string(),
        false,
    ));
    let turn = &array(&merged)[0];
    assert_date(turn, "endedAt", 1200.0);
    assert_eq!(
        turn.get("endInferred").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(turn.get("endedAt").is_some());
}

#[test]
fn settling_confirmed_runs_ends_every_running_turn_and_is_idempotent() {
    let done = with_field(
        with_field(
            with_field(
                with_field(
                    with_field(
                        with_field(
                            turn_value(
                                Some(1),
                                &[("prompt-1", "go", 10.0)],
                                &[("answer-1", "done", 11.0)],
                            ),
                            "startedAt",
                            json!(10.0),
                        ),
                        "endedAt",
                        json!(20.0),
                    ),
                    "endedReason",
                    json!("completed"),
                ),
                "firstSeq",
                json!(10),
            ),
            "lastTurn",
            json!(1),
        ),
        "lastTurn",
        json!(1),
    );
    let running = with_field(
        with_field(
            with_field(
                with_field(
                    turn_value(Some(2), &[("prompt-2", "running", 20.0)], &[]),
                    "startedAt",
                    json!(30.0),
                ),
                "firstSeq",
                json!(30),
            ),
            "lastTurn",
            json!(2),
        ),
        "lastTurn",
        json!(2),
    );
    let input = json!([done, running]);
    let output = parse_result(settling_confirmed_runs_json(&input.to_string(), 40.0));
    let turns = array(&output);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0], parse(&input.as_array().unwrap()[0].to_string()));
    assert_date(&turns[1], "endedAt", 40.0);
    assert_eq!(
        turns[1].get("endInferred").and_then(JsonValue::as_bool),
        Some(true)
    );
    assert!(turns[1].get("endedReason").is_none());
    assert!(turns[1].get("endSeq").is_none());
    let again = parse_result(settling_confirmed_runs_json(&output.to_string(), 40.0));
    assert_eq!(again, output);
    assert!(settling_confirmed_runs_json(&input.to_string(), f64::NAN).is_err());
}

// ---------------------------------------------------------------------------
// Direct method semantics
// ---------------------------------------------------------------------------

#[test]
fn item_precedes_orders_by_seq_then_time_then_presence() {
    let a = message_item("seq-2", MessageRole::Assistant, "third", 100.0);
    let b = message_item("seq-10", MessageRole::User, "first", 50.0);
    // Both have a seq: seq wins over time.
    assert!(a.precedes(&b));
    assert!(!b.precedes(&a));

    let same_time_10 = message_item("seq-10", MessageRole::User, "ten", 100.0);
    let same_time_11 = message_item("seq-11", MessageRole::User, "eleven", 100.0);
    assert!(same_time_10.precedes(&same_time_11));

    let unpositioned = message_item("unknown", MessageRole::User, "no seq", 2.0);
    let positioned = message_item("seq-9", MessageRole::User, "positioned", 1.0);
    assert!(positioned.precedes(&unpositioned));
    assert!(!unpositioned.precedes(&positioned));

    let same_time_unpositioned = message_item("unknown", MessageRole::User, "no seq", 1.0);
    assert!(positioned.precedes(&same_time_unpositioned));
    assert!(!same_time_unpositioned.precedes(&positioned));
}

#[test]
fn turn_ids_order_and_failed_end_only_semantics() {
    let mut turn = ConversationTurn {
        turn: None,
        last_turn: None,
        prompts: vec![message_item("seq-10", MessageRole::User, "p", 10.0)],
        steps: Vec::new(),
        step_count: None,
        started_at: None,
        ended_at: None,
        ended_reason: None,
        end_inferred: None,
        first_seq: None,
        end_seq: None,
        token_usage: None,
        branch_unavailable: None,
        deliverables: None,
    };
    assert_eq!(turn.id(), "unopened-10");
    assert!(turn.order_seq() == Some(10));
    let empty = ConversationTurn {
        prompts: Vec::new(),
        ..turn.clone()
    };
    assert_eq!(empty.id(), "unopened-head");
    assert_eq!(empty.order_seq(), None);
    turn.turn = Some(5);
    assert_eq!(turn.id(), "5");

    let end_only = ConversationTurn {
        turn: Some(3),
        last_turn: Some(3),
        prompts: Vec::new(),
        steps: vec![ConversationItem::Failure {
            id: "seq-2".to_string(),
            message: "error".to_string(),
            at: date(2.0),
        }],
        step_count: None,
        started_at: None,
        ended_at: Some(date(3.0)),
        ended_reason: Some("error".to_string()),
        end_inferred: None,
        first_seq: Some(2),
        end_seq: Some(2),
        token_usage: None,
        branch_unavailable: None,
        deliverables: None,
    };
    assert!(end_only.is_end_only());
    assert!(end_only.failed());
    assert!(!end_only.is_running());
    assert_eq!(end_only.began_at(), Some(date(2.0)));

    let failure_with_message = ConversationTurn {
        ended_reason: None,
        steps: vec![message_item(
            "seq-4",
            MessageRole::Assistant,
            "answered",
            4.0,
        )],
        started_at: None,
        ended_at: Some(date(5.0)),
        ..end_only.clone()
    };
    assert!(!failure_with_message.is_end_only());
    assert!(!failure_with_message.failed());
    assert_eq!(failure_with_message.began_at(), Some(date(4.0)));

    let aborted = ConversationTurn {
        ended_reason: Some("aborted".to_string()),
        ..end_only
    };
    assert!(aborted.failed());
    assert!(aborted.is_end_only());
}

#[test]
fn turn_merging_and_prepending_metadata_rules() {
    let first = ConversationTurn {
        turn: Some(1),
        last_turn: Some(1),
        prompts: Vec::new(),
        steps: Vec::new(),
        step_count: None,
        started_at: Some(date(0.0)),
        ended_at: Some(date(10.0)),
        ended_reason: Some("completed".to_string()),
        end_inferred: None,
        first_seq: Some(1),
        end_seq: Some(10),
        token_usage: Some(TurnTokenUsage { total_tokens: 100 }),
        branch_unavailable: Some(false),
        deliverables: None,
    };
    let chain = ConversationTurn {
        turn: Some(1),
        last_turn: Some(2),
        steps: Vec::new(),
        started_at: Some(date(0.0)),
        ended_at: Some(date(20.0)),
        ended_reason: Some("completed".to_string()),
        end_inferred: None,
        first_seq: Some(1),
        end_seq: Some(20),
        token_usage: Some(TurnTokenUsage { total_tokens: 200 }),
        branch_unavailable: Some(false),
        deliverables: None,
        ..first.clone()
    };
    let merged = first.merging(&chain).merging(&first);
    assert_eq!(merged.last_turn, Some(2));
    assert_eq!(merged.end_seq, Some(20));
    assert_eq!(
        merged.token_usage,
        Some(TurnTokenUsage { total_tokens: 200 })
    );

    let running = ConversationTurn {
        turn: Some(1),
        last_turn: Some(2),
        steps: Vec::new(),
        started_at: Some(date(0.0)),
        ended_at: None,
        ended_reason: None,
        end_inferred: None,
        first_seq: Some(1),
        end_seq: None,
        token_usage: None,
        branch_unavailable: None,
        deliverables: None,
        ..first.clone()
    };
    let refreshed = first.merging(&running).merging(&first);
    assert!(refreshed.is_running());
    assert_eq!(refreshed.ended_reason, None);
    assert_eq!(refreshed.end_seq, None);
    assert_eq!(refreshed.token_usage, None);

    let known = ConversationTurn {
        turn: Some(1),
        last_turn: Some(1),
        prompts: Vec::new(),
        steps: Vec::new(),
        step_count: None,
        started_at: Some(date(0.0)),
        ended_at: Some(date(10.0)),
        ended_reason: Some("completed".to_string()),
        end_inferred: None,
        first_seq: Some(1),
        end_seq: Some(10),
        token_usage: Some(TurnTokenUsage { total_tokens: 123 }),
        branch_unavailable: Some(false),
        deliverables: None,
    };
    let partial = ConversationTurn {
        started_at: None,
        token_usage: None,
        branch_unavailable: None,
        ..known.clone()
    };
    let merged = partial.merging(&known).merging(&partial);
    assert_eq!(merged.end_seq, Some(10));
    assert_eq!(
        merged.token_usage,
        Some(TurnTokenUsage { total_tokens: 123 })
    );
    assert_eq!(merged.branch_unavailable, Some(false));

    let finished = ConversationTurn {
        deliverables: Some(vec![DeliveredFile {
            path: "docs/report.md".to_string(),
            detail: Some("报告".to_string()),
        }]),
        ..first.clone()
    };
    let cut = ConversationTurn {
        deliverables: None,
        ..first.clone()
    };
    assert_eq!(cut.merging(&finished).deliverables, finished.deliverables);
    assert!(cut.files().is_empty());
    assert_eq!(finished.files().len(), 1);
    assert_eq!(first.duration(), Some(10.0));
    assert_eq!(first.elapsed(date(40.0)), Some(10.0));
    assert_eq!(running.elapsed(date(40.0)), Some(40.0));

    let prepended = first.prepending(&[
        message_item("seq-1", MessageRole::User, "earlier", 0.0),
        message_item("seq-2", MessageRole::User, "later", 1.0),
    ]);
    assert_eq!(prepended.prompts.len(), 2);
    assert_eq!(prepended.turn, first.turn);
    assert_eq!(prepended.ended_at, first.ended_at);
}
