//! Tests for the pure port of `SessionOperationOutbox`.

use mizar_session::{apply_json, restore_json};
use serde_json::{json, Map, Value};

const BASE: &str = "2023-11-14T22:13:20Z";
const SOON: &str = "2023-11-14T22:14:20Z";
const LATER: &str = "2023-11-14T22:15:20Z";
const LATER2: &str = "2023-11-14T22:16:20Z";
const BEFORE_24H: &str = "2023-11-15T22:13:19Z";
const AFTER_24H: &str = "2023-11-15T22:13:20Z";
const AFTER_24H_PLUS_HOUR: &str = "2023-11-15T23:13:20Z";

fn apply_raw(journal: &str, command: &Value, now: &str) -> Value {
    let output = apply_json(journal, &command.to_string(), now);
    serde_json::from_str(&output).expect("envelope is JSON")
}

fn cmd(name: &str, fields: Value) -> Value {
    let mut map = Map::new();
    map.insert("type".to_string(), Value::String(name.to_string()));
    if let Value::Object(fields) = fields {
        for (key, value) in fields {
            map.insert(key, value);
        }
    }
    Value::Object(map)
}

fn bare(name: &str) -> Value {
    cmd(name, json!({}))
}

struct TestApp {
    journal: String,
}

impl TestApp {
    fn new() -> Self {
        Self {
            journal: restore_json(None).expect("fresh journal"),
        }
    }

    fn from_journal(journal: &str) -> Self {
        let normalized = restore_json(Some(journal)).expect("valid journal");
        Self {
            journal: normalized,
        }
    }

    fn raw(&mut self, command: Value, now: &str) -> Value {
        let envelope = apply_raw(&self.journal, &command, now);
        if let Some(journal) = envelope.get("journal") {
            if !journal.is_null() {
                self.journal = serde_json::to_string(journal).expect("journal serializes");
            }
        }
        envelope
    }

    fn ok(&mut self, command: Value, now: &str) -> Value {
        let envelope = self.raw(command, now);
        assert!(
            envelope.get("error").is_none(),
            "unexpected error envelope: {envelope}"
        );
        assert!(envelope.get("errorId").is_none());
        assert!(envelope.get("result").is_some());
        envelope["result"].clone()
    }

    fn err(&mut self, command: Value, now: &str) -> (String, Option<String>) {
        let envelope = self.raw(command, now);
        let code = envelope["error"]
            .as_str()
            .unwrap_or_else(|| panic!("expected error envelope: {envelope}"))
            .to_string();
        assert_eq!(envelope["result"], Value::Null);
        let error_id = envelope
            .get("errorId")
            .and_then(Value::as_str)
            .map(str::to_string);
        (code, error_id)
    }

    fn query(&self, name: &str, fields: Value) -> Value {
        let envelope = apply_raw(&self.journal, &cmd(name, fields), BASE);
        assert!(envelope.get("error").is_none(), "query failed: {envelope}");
        envelope["result"].clone()
    }

    fn journal_value(&self) -> Value {
        serde_json::from_str(&self.journal).expect("journal JSON")
    }
}

fn agent(host_id: &str) -> Value {
    json!({
        "serverMode": "local",
        "canonicalOrigin": "http://127.0.0.1:1",
        "hostId": host_id,
        "agentId": "agent-1"
    })
}

fn scope(session_id: &str) -> Value {
    json!({
        "agent": agent("iphone-1"),
        "sessionId": session_id
    })
}

fn scope_with_agent(agent_value: Value, session_id: &str) -> Value {
    json!({
        "agent": agent_value,
        "sessionId": session_id
    })
}

fn config(model: Option<&str>, effort: Option<&str>, permission: Option<&str>) -> Value {
    let mut map = Map::new();
    if let Some(model_name) = model {
        let mut model_map = Map::new();
        model_map.insert("provider".to_string(), json!("provider-1"));
        model_map.insert("model".to_string(), json!(model_name));
        if let Some(effort_value) = effort {
            model_map.insert("reasoningEffort".to_string(), json!(effort_value));
        }
        map.insert("model".to_string(), Value::Object(model_map));
    }
    if let Some(preset) = permission {
        map.insert("permissionPreset".to_string(), json!(preset));
    }
    Value::Object(map)
}

fn default_config() -> Value {
    config(Some("model-a"), Some("high"), Some("workspace-write"))
}

fn pending_upload() -> Value {
    json!({ "pending": {} })
}

fn attachment(id: &str, kind: &str, upload: Value) -> Value {
    json!({
        "id": id,
        "localReference": format!("Application Support/Attachments/{id}"),
        "kind": kind,
        "name": "local-1.png",
        "mediaType": "image/png",
        "upload": upload
    })
}

fn begin_draft_command(draft_id: &str) -> Value {
    cmd(
        "beginDraft",
        json!({
            "agent": agent("iphone-1"),
            "text": "first prompt",
            "configuration": default_config(),
            "expectedRevision": "revision-0",
            "workspacePath": "/workspace",
            "draftId": draft_id,
            "createOperationId": format!("{draft_id}-create"),
            "settingsOperationId": format!("{draft_id}-settings")
        }),
    )
}

fn begin_default(app: &mut TestApp, draft_id: &str) -> Value {
    app.ok(begin_draft_command(draft_id), BASE)
}

fn select_command(scope_value: Value, operation_id: &str, configuration: Value) -> Value {
    cmd(
        "recordSelection",
        json!({
            "scope": scope_value,
            "configuration": configuration,
            "operationId": operation_id
        }),
    )
}

fn queue_command(
    scope_value: Value,
    operation_id: &str,
    draft_id: &str,
    text: &str,
    configuration: Value,
) -> Value {
    cmd(
        "queueMessage",
        json!({
            "scope": scope_value,
            "text": text,
            "expectedRevision": "revision-1",
            "expectedTurnConfig": configuration,
            "operationId": operation_id,
            "draftId": draft_id
        }),
    )
}

fn find_operation(operations: &Value, id: &str) -> Option<Value> {
    operations
        .as_array()
        .and_then(|items| items.iter().find(|item| item["id"] == id).cloned())
}

fn app_operation(app: &TestApp, scope_value: &Value, id: &str) -> Option<Value> {
    let operations = app.query("operations", json!({ "scope": scope_value }));
    find_operation(&operations, id)
}

fn journal_operation<'a>(journal: &'a Value, id: &str) -> &'a Value {
    journal["operations"]
        .as_array()
        .expect("operations array")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("operation {id} missing from journal"))
}

fn prepare_command(scope_value: Value, operation_id: &str) -> Value {
    cmd(
        "prepareSubmission",
        json!({ "scope": scope_value, "operationId": operation_id }),
    )
}

fn host_result_command(scope_value: Value, operation_id: &str, result: Value) -> Value {
    cmd(
        "recordHostResult",
        json!({
            "scope": scope_value,
            "operationId": operation_id,
            "result": result
        }),
    )
}

fn restore_json_from_envelope(envelope: &Value) -> Value {
    let text = serde_json::to_string(&envelope["journal"]).expect("journal string");
    let normalized = restore_json(Some(&text)).expect("valid journal");
    serde_json::from_str(&normalized).expect("normalized JSON")
}

// ---------------------------------------------------------------------------
// Restore and corrupt journal validation
// ---------------------------------------------------------------------------

#[test]
fn restore_fresh_and_normalize_valid_journal() {
    let fresh = restore_json(None).expect("fresh journal");
    assert_eq!(
        serde_json::from_str::<Value>(&fresh).unwrap(),
        json!({
            "schemaVersion": 1,
            "drafts": [],
            "intents": [],
            "operations": []
        })
    );
    let normalized = restore_json(Some(&fresh)).expect("round trip");
    assert_eq!(normalized, fresh);

    // Whitespace, field order, unknown fields and offset dates normalize.
    let stored = r#"
        {
            "schemaVersion": 1,
            "extra": true,
            "operations": [
                {
                    "id": "op-1",
                    "scope": {
                        "agent": {
                            "serverMode": "selfHosted",
                            "canonicalOrigin": "https://example.test",
                            "accountId": null,
                            "hostId": "host",
                            "agentId": "agent",
                            "ignored": 1
                        },
                        "sessionId": "session-1"
                    },
                    "kind": { "createSession": {} },
                    "dependsOn": [],
                    "createdAt": "2023-11-14T23:13:20+01:00",
                    "updatedAt": "2023-11-14T22:13:20Z",
                    "submissionCount": 0,
                    "state": { "ready": {} },
                    "confirmedAt": null
                }
            ],
            "intents": [],
            "drafts": []
        }
    "#;
    let normalized = restore_json(Some(stored)).expect("valid stored journal");
    let value: Value = serde_json::from_str(&normalized).unwrap();
    assert!(value.get("extra").is_none());
    let operation = &value["operations"][0];
    assert_eq!(operation["createdAt"], "2023-11-14T22:13:20Z");
    assert!(operation.get("confirmedAt").is_none());
    assert!(operation["scope"]["agent"].get("accountId").is_none());
    assert_eq!(operation["scope"]["agent"]["serverMode"], "selfHosted");
}

#[test]
fn restore_rejects_corrupt_journals() {
    let fresh = restore_json(None).unwrap();
    let fresh_value: Value = serde_json::from_str(&fresh).unwrap();

    let corrupt_texts: Vec<String> = vec![
        "not json".to_string(),
        "[]".to_string(),
        "{}".to_string(),
        r#"{"schemaVersion":2,"drafts":[],"intents":[],"operations":[]}"#.to_string(),
        r#"{"schemaVersion":"1","drafts":[],"intents":[],"operations":[]}"#.to_string(),
        r#"{"schemaVersion":1,"drafts":[],"intents":[]}"#.to_string(),
    ];
    for text in corrupt_texts {
        assert_eq!(
            restore_json(Some(&text)),
            Err("corruptJournal".to_string()),
            "text: {text}"
        );
    }

    type JournalMutation = Box<dyn Fn(&mut Value)>;
    let corrupt_mutations: Vec<(&str, JournalMutation)> = vec![
        (
            "draft empty id",
            Box::new(|value| value["drafts"][0]["id"] = json!("")),
        ),
        (
            "draft duplicate id",
            Box::new(|value| {
                let draft = value["drafts"][0].clone();
                value["drafts"].as_array_mut().unwrap().push(draft);
            }),
        ),
        (
            "draft empty scope",
            Box::new(|value| value["drafts"][0]["scope"]["sessionId"] = json!("  \n")),
        ),
        (
            "draft invalid date",
            Box::new(|value| value["drafts"][0]["createdAt"] = json!("yesterday")),
        ),
        (
            "draft fractional date",
            Box::new(|value| {
                value["drafts"][0]["createdAt"] = json!("2023-11-14T22:13:20.500Z");
            }),
        ),
        (
            "draft missing text",
            Box::new(|value| {
                value["drafts"][0].as_object_mut().unwrap().remove("text");
            }),
        ),
        (
            "draft bad agent mode",
            Box::new(|value| value["drafts"][0]["scope"]["agent"]["serverMode"] = json!("remote")),
        ),
        (
            "operation empty id",
            Box::new(|value| value["operations"][0]["id"] = json!("")),
        ),
        (
            "operation duplicate id",
            Box::new(|value| {
                let operation = value["operations"][0].clone();
                value["operations"].as_array_mut().unwrap().push(operation);
            }),
        ),
        (
            "operation unknown dependency",
            Box::new(|value| value["operations"][0]["dependsOn"] = json!(["missing"])),
        ),
        (
            "operation invalid state shape",
            Box::new(|value| {
                value["operations"][0]["state"] = json!({ "rejected": { "_0": "x" } })
            }),
        ),
        (
            "operation unknown state",
            Box::new(|value| value["operations"][0]["state"] = json!({ "mystery": {} })),
        ),
        (
            "operation missing submission count",
            Box::new(|value| {
                value["operations"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("submissionCount");
            }),
        ),
        (
            "operation float submission count",
            Box::new(|value| value["operations"][0]["submissionCount"] = json!(1.5)),
        ),
        (
            "intent zero generation",
            Box::new(|value| value["intents"][0]["generation"] = json!(0)),
        ),
        (
            "intent unknown setting operation",
            Box::new(|value| value["intents"][0]["settingOperationID"] = json!("missing")),
        ),
        (
            "intent unknown bound message",
            Box::new(|value| value["intents"][0]["boundMessageIDs"] = json!(["missing"])),
        ),
        (
            "intent duplicate scope generation",
            Box::new(|value| {
                let intent = value["intents"][0].clone();
                value["intents"].as_array_mut().unwrap().push(intent);
            }),
        ),
        (
            "intent invalid permission change",
            Box::new(|value| {
                value["intents"][0]["permissionChange"] = json!({ "bogus": {} });
            }),
        ),
    ];

    let base = {
        let mut app = TestApp::new();
        let draft = begin_default(&mut app, "draft-1");
        // Add an intent/operation chain usable by mutations below.
        let _ = draft;
        app.journal_value()
    };

    for (label, mutate) in corrupt_mutations {
        let mut value = base.clone();
        mutate(&mut value);
        let text = serde_json::to_string(&value).unwrap();
        assert_eq!(
            restore_json(Some(&text)),
            Err("corruptJournal".to_string()),
            "case: {label}"
        );
    }

    // Sanity: the base journal itself is valid.
    let _ = fresh_value;
    assert!(restore_json(Some(&serde_json::to_string(&base).unwrap())).is_ok());
}

#[test]
fn apply_reports_corrupt_journal_and_bad_command() {
    let valid = restore_json(None).unwrap();
    let invalid = apply_raw("not json", &bare("drafts"), BASE);
    assert_eq!(invalid["error"], "corruptJournal");
    assert_eq!(invalid["result"], Value::Null);
    assert_eq!(invalid["journal"], Value::Null);
    assert!(invalid.get("errorId").is_none());

    let schema_invalid = r#"{"schemaVersion":2,"drafts":[],"intents":[],"operations":[]}"#;
    let invalid = apply_raw(schema_invalid, &bare("drafts"), BASE);
    assert_eq!(invalid["error"], "corruptJournal");
    assert_eq!(invalid["journal"], Value::Null);

    let normalized: Value = serde_json::from_str(&valid).unwrap();
    let bad_json = apply_raw(&valid, &json!({"type": "drafts"}), "not a date");
    assert_eq!(bad_json["error"], "badCommand");
    assert_eq!(bad_json["journal"], normalized);
    assert_eq!(bad_json["result"], Value::Null);

    let malformed = apply_json(&valid, "{oops", BASE);
    let envelope: Value = serde_json::from_str(&malformed).unwrap();
    assert_eq!(envelope["error"], "badCommand");
    assert_eq!(envelope["journal"], normalized);

    let unknown = apply_raw(&valid, &cmd("unknownCommand", json!({})), BASE);
    assert_eq!(unknown["error"], "badCommand");
    assert_eq!(unknown["journal"], normalized);
    assert_eq!(unknown["result"], Value::Null);

    let non_object = apply_raw(&valid, &json!([1, 2, 3]), BASE);
    assert_eq!(non_object["error"], "badCommand");

    let wrong_field = apply_raw(
        &valid,
        &cmd("latestIntent", json!({ "scope": session_scope_missing() })),
        BASE,
    );
    assert_eq!(wrong_field["error"], "badCommand");
}

fn session_scope_missing() -> Value {
    json!({})
}

#[test]
fn apply_accepts_flat_typed_command_aliases() {
    let mut app = TestApp::new();
    let draft = begin_default(&mut app, "draft-1");
    let scope_value = draft["scope"].clone();

    let via_command_key = apply_raw(&app.journal, &json!({"command": "drafts"}), BASE);
    assert!(via_command_key.get("error").is_none());
    assert_eq!(via_command_key["result"].as_array().unwrap().len(), 1);

    let via_enum_shape = apply_raw(
        &app.journal,
        &json!({"latestIntent": {"scope": scope_value}}),
        BASE,
    );
    assert!(via_enum_shape.get("error").is_none());
    assert_eq!(via_enum_shape["result"]["generation"], 1);

    let via_bare = apply_raw(&app.journal, &json!({"recoverUnsubmitted": {}}), BASE);
    assert!(via_bare.get("error").is_none());
    assert_eq!(via_bare["result"], json!([]));
}

// ---------------------------------------------------------------------------
// beginDraft / bindDraft
// ---------------------------------------------------------------------------

#[test]
fn begin_draft_creates_chain_and_validates_identities() {
    let mut app = TestApp::new();
    let draft = begin_default(&mut app, "draft-1");
    assert_eq!(draft["id"], "draft-1");
    assert_eq!(draft["scope"]["sessionId"], "draft-draft-1");
    assert_eq!(draft["text"], "first prompt");
    assert_eq!(draft["workspacePath"], "/workspace");
    assert_eq!(draft["createOperationID"], "draft-1-create");
    assert_eq!(draft["createdAt"], BASE);
    assert_eq!(draft["updatedAt"], BASE);

    let scope_value = draft["scope"].clone();
    let operations = app.query("operations", json!({ "scope": scope_value }));
    let items = operations.as_array().unwrap();
    assert_eq!(items.len(), 2);
    let create = find_operation(&operations, "draft-1-create").unwrap();
    assert_eq!(create["kind"], json!({ "createSession": {} }));
    assert_eq!(create["state"], json!({ "ready": {} }));
    assert_eq!(create["dependsOn"], json!([]));
    assert_eq!(create["submissionCount"], 0);
    assert_eq!(create["createdAt"], BASE);
    assert_eq!(create["updatedAt"], BASE);
    assert!(create.get("confirmedAt").is_none());

    let settings = find_operation(&operations, "draft-1-settings").unwrap();
    assert_eq!(
        settings["kind"],
        json!({
            "updateSettings": {
                "configuration": default_config(),
                "expectedRevision": "revision-0"
            }
        })
    );
    assert_eq!(settings["dependsOn"], json!(["draft-1-create"]));
    assert_eq!(settings["state"], json!({ "ready": {} }));

    let intent = app.query("latestIntent", json!({ "scope": scope_value }));
    assert_eq!(intent["generation"], 1);
    assert_eq!(intent["configuration"], default_config());
    assert_eq!(intent["permissionChange"], json!({ "unchanged": {} }));
    assert_eq!(intent["settingOperationID"], "draft-1-settings");
    assert_eq!(intent["boundMessageIDs"], json!([]));
    assert_eq!(intent["createdAt"], BASE);
    assert_eq!(intent["updatedAt"], BASE);

    let drafts = app.query("drafts", json!({}));
    assert_eq!(drafts, json!([draft]));

    let before = app.journal_value();
    let (code, id) = app.err(begin_draft_command("draft-1"), SOON);
    assert_eq!(code, "duplicateIdentity");
    assert_eq!(id, None);
    assert_eq!(app.journal_value(), before);

    let duplicate_ops = cmd(
        "beginDraft",
        json!({
            "agent": agent("iphone-1"),
            "text": "x",
            "configuration": default_config(),
            "draftId": "draft-2",
            "createOperationId": "draft-1-create",
            "settingsOperationId": "draft-2-settings"
        }),
    );
    assert_eq!(app.err(duplicate_ops, BASE).0, "duplicateIdentity");

    let equal_ops = cmd(
        "beginDraft",
        json!({
            "agent": agent("iphone-1"),
            "text": "x",
            "configuration": default_config(),
            "draftId": "draft-3",
            "createOperationId": "same-id",
            "settingsOperationId": "same-id"
        }),
    );
    assert_eq!(app.err(equal_ops, BASE).0, "duplicateIdentity");

    // Optional fields omitted.
    let minimal = cmd(
        "beginDraft",
        json!({
            "agent": agent("iphone-1"),
            "text": "minimal",
            "configuration": default_config(),
            "draftId": "draft-min",
            "createOperationId": "draft-min-create",
            "settingsOperationId": "draft-min-settings"
        }),
    );
    let draft = app.ok(minimal, LATER);
    assert!(draft.get("workspacePath").is_none());
    let settings = app_operation(&app, &draft["scope"], "draft-min-settings").unwrap();
    assert!(settings["kind"]["updateSettings"]
        .get("expectedRevision")
        .is_none());
}

#[test]
fn draft_binding_guards_and_rewrite() {
    let mut app = TestApp::new();
    let draft = begin_default(&mut app, "draft-1");
    let draft_scope = draft["scope"].clone();

    // Empty target session id.
    let (code, _) = app.err(
        cmd(
            "bindDraft",
            json!({
                "draftId": "draft-1",
                "targetScope": scope("")
            }),
        ),
        BASE,
    );
    assert_eq!(code, "scopeMismatch");

    let (code, _) = app.err(
        cmd(
            "bindDraft",
            json!({
                "draftId": "missing",
                "targetScope": scope("session-assigned")
            }),
        ),
        BASE,
    );
    assert_eq!(code, "draftNotFound");

    // Binding to the same scope returns the draft without mutation.
    let before = app.journal_value();
    let same = app.ok(
        cmd(
            "bindDraft",
            json!({
                "draftId": "draft-1",
                "targetScope": draft_scope.clone()
            }),
        ),
        SOON,
    );
    assert_eq!(same, draft);
    assert_eq!(app.journal_value(), before);

    // Agent mismatch.
    let other_agent = agent("iphone-2");
    let target_other_agent = scope_with_agent(other_agent, "session-assigned");
    let (code, _) = app.err(
        cmd(
            "bindDraft",
            json!({
                "draftId": "draft-1",
                "targetScope": target_other_agent
            }),
        ),
        SOON,
    );
    assert_eq!(code, "agentMismatch");
    assert_eq!(app.query("draft", json!({ "scope": draft_scope })), draft);

    // Draft scope cannot submit settings before binding.
    let (code, _) = app.err(
        prepare_command(draft_scope.clone(), "draft-1-settings"),
        SOON,
    );
    assert_eq!(code, "operationNotReady");

    // Complete the create operation, then bind.
    app.ok(prepare_command(draft_scope.clone(), "draft-1-create"), SOON);
    assert_eq!(
        app.ok(
            host_result_command(
                draft_scope.clone(),
                "draft-1-create",
                json!({ "accepted": {} })
            ),
            SOON,
        ),
        Value::Null
    );
    assert_eq!(
        app.ok(
            host_result_command(
                draft_scope.clone(),
                "draft-1-create",
                json!({ "completed": {} })
            ),
            SOON,
        ),
        Value::Null
    );

    let target = scope("session-assigned");
    let bound = app.ok(
        cmd(
            "bindDraft",
            json!({
                "draftId": "draft-1",
                "targetScope": target.clone()
            }),
        ),
        LATER,
    );
    assert_eq!(bound["id"], "draft-1");
    assert_eq!(bound["scope"], target);
    assert_eq!(bound["createdAt"], BASE);
    assert_eq!(bound["updatedAt"], LATER);

    let bound_operations = app.query("operations", json!({ "scope": target }));
    let ids: Vec<&str> = bound_operations
        .as_array()
        .unwrap()
        .iter()
        .map(|operation| operation["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["draft-1-create", "draft-1-settings"]);
    assert!(bound_operations
        .as_array()
        .unwrap()
        .iter()
        .all(|operation| operation["scope"] == target));
    assert!(bound_operations
        .as_array()
        .unwrap()
        .iter()
        .all(|operation| operation["updatedAt"] == LATER));
    assert!(app
        .query("operations", json!({ "scope": draft_scope }))
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(
        app.query("draft", json!({ "scope": draft_scope })),
        Value::Null
    );
    assert_eq!(
        app.query("latestIntent", json!({ "scope": draft_scope })),
        Value::Null
    );
    assert_eq!(
        app.query("latestIntent", json!({ "scope": target }))["settingOperationID"],
        "draft-1-settings"
    );
    let prepared = app.ok(prepare_command(target.clone(), "draft-1-settings"), LATER);
    assert_eq!(prepared["state"], json!({ "submitting": {} }));
    assert_eq!(prepared["submissionCount"], 1);

    // Occupied target scope by existing draft/intent/operations.
    app.ok(begin_draft_command("draft-2"), BASE);
    let (code, _) = app.err(
        cmd(
            "bindDraft",
            json!({
                "draftId": "draft-2",
                "targetScope": target.clone()
            }),
        ),
        LATER,
    );
    assert_eq!(code, "targetScopeOccupied");

    // Occupied by an ordinary session's intents only.
    let occupied = scope("session-occupied");
    app.ok(
        select_command(occupied.clone(), "occupied-settings", default_config()),
        BASE,
    );
    let (code, _) = app.err(
        cmd(
            "bindDraft",
            json!({
                "draftId": "draft-2",
                "targetScope": occupied
            }),
        ),
        LATER,
    );
    assert_eq!(code, "targetScopeOccupied");
}

// ---------------------------------------------------------------------------
// recordSelection / queueMessage
// ---------------------------------------------------------------------------

#[test]
fn selection_merges_freezes_and_starts_new_generation() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let first_config = config(Some("model-a"), Some("high"), Some("workspace-write"));
    let frozen_config = config(Some("model-b"), Some("medium"), Some("workspace-write"));
    let next_config = config(Some("model-c"), Some("low"), Some("workspace-write"));

    let first = app.ok(
        select_command(target.clone(), "sel-op-1", first_config.clone()),
        BASE,
    );
    assert_eq!(first["generation"], 1);
    assert_eq!(first["settingOperationID"], "sel-op-1");
    assert_eq!(first["boundMessageIDs"], json!([]));
    assert_eq!(first["createdAt"], BASE);

    let second = app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": frozen_config,
                "expectedRevision": "revision-1",
                "operationId": "unused-operation-id"
            }),
        ),
        SOON,
    );
    assert_eq!(second["settingOperationID"], "sel-op-1");
    assert_eq!(second["generation"], 2);
    assert_eq!(second["createdAt"], BASE);
    assert_eq!(second["updatedAt"], SOON);
    assert_eq!(second["configuration"], frozen_config);

    let operations = app.query("operations", json!({ "scope": target }));
    assert_eq!(operations.as_array().unwrap().len(), 1);
    let settings = find_operation(&operations, "sel-op-1").unwrap();
    assert_eq!(
        settings["kind"],
        json!({
            "updateSettings": {
                "configuration": frozen_config,
                "expectedRevision": "revision-1"
            }
        })
    );
    assert_eq!(settings["createdAt"], BASE);
    assert_eq!(settings["updatedAt"], SOON);
    assert_eq!(settings["submissionCount"], 0);

    let queued = app.ok(
        queue_command(
            target.clone(),
            "msg-1",
            "draft-a",
            "ship the change",
            config(Some("ignored"), None, None),
        ),
        LATER,
    );
    assert_eq!(queued["operationID"], "msg-1");
    assert_eq!(queued["draftID"], "draft-a");
    assert_eq!(queued["scope"], target);
    assert_eq!(queued["snapshot"], frozen_config);
    assert_eq!(queued["dependsOn"], json!(["sel-op-1"]));
    assert_eq!(queued["attachments"], json!([]));
    assert_eq!(queued["mode"], "queue");

    let latest = app.query("latestIntent", json!({ "scope": target }));
    assert_eq!(latest["boundMessageIDs"], json!(["msg-1"]));
    assert_eq!(latest["updatedAt"], LATER);
    assert_eq!(latest["configuration"], frozen_config);

    let third = app.ok(
        select_command(target.clone(), "sel-op-2", next_config.clone()),
        LATER,
    );
    assert_eq!(third["settingOperationID"], "sel-op-2");
    assert_eq!(third["generation"], 3);
    assert_eq!(third["boundMessageIDs"], json!([]));
    assert_eq!(third["createdAt"], BASE);
    assert_eq!(third["updatedAt"], LATER);
    assert_eq!(third["configuration"], next_config);

    let operations = app.query("operations", json!({ "scope": target }));
    assert_eq!(operations.as_array().unwrap().len(), 3);
    let message = find_operation(&operations, "msg-1").unwrap();
    assert_eq!(message["kind"]["sendMessage"]["snapshot"], frozen_config);
    let old_settings = find_operation(&operations, "sel-op-1").unwrap();
    assert_eq!(
        old_settings["kind"]["updateSettings"]["configuration"],
        frozen_config
    );

    // Draft was created by queueMessage and updated at the same instant.
    let draft = app.query("draft", json!({ "scope": target }));
    assert_eq!(draft["id"], "draft-a");
    assert_eq!(draft["text"], "ship the change");
    assert_eq!(draft["createdAt"], LATER);
    assert_eq!(draft["updatedAt"], LATER);
    assert!(draft.get("workspacePath").is_none());
    assert!(draft.get("createOperationID").is_none());
}

#[test]
fn selection_downgrade_pauses_unsubmitted_messages() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let high = config(Some("model-a"), Some("high"), Some("danger-full-access"));
    let low = config(Some("model-a"), Some("high"), Some("workspace-write"));

    app.ok(select_command(target.clone(), "set-1", high.clone()), BASE);
    app.ok(
        queue_command(
            target.clone(),
            "msg-1",
            "draft-a",
            "high work",
            high.clone(),
        ),
        SOON,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-2",
            "draft-a",
            "more high work",
            high.clone(),
        ),
        SOON,
    );
    app.ok(prepare_command(target.clone(), "set-1"), SOON);
    app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": target,
                "operationId": "set-1",
                "configuration": high,
                "revision": "revision-confirmed"
            }),
        ),
        SOON,
    );
    let submitted = app.ok(prepare_command(target.clone(), "msg-1"), SOON);
    assert_eq!(submitted["state"], json!({ "submitting": {} }));

    let intent = app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": low,
                "permissionChange": { "knownDowngrade": {} },
                "operationId": "set-2"
            }),
        ),
        LATER,
    );
    assert_eq!(intent["permissionChange"], json!({ "knownDowngrade": {} }));

    let ops = app.query("operations", json!({ "scope": target }));
    let msg1 = find_operation(&ops, "msg-1").unwrap();
    assert_eq!(msg1["state"], json!({ "submitting": {} }));
    let msg2 = find_operation(&ops, "msg-2").unwrap();
    assert_eq!(
        msg2["state"],
        json!({
            "paused": {
                "_0": {
                    "permissionDowngraded": {
                        "expected": "danger-full-access",
                        "current": "workspace-write"
                    }
                }
            }
        })
    );
    assert_eq!(msg2["updatedAt"], LATER);
    let (code, _) = app.err(prepare_command(target.clone(), "msg-2"), LATER2);
    assert_eq!(code, "operationNotReady");

    // Same permission preset is left alone, including an omitted preset.
    app.ok(
        queue_command(target.clone(), "msg-3", "draft-a", "low work", low.clone()),
        LATER,
    );
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": low,
                "permissionChange": { "knownDowngrade": {} },
                "operationId": "set-3"
            }),
        ),
        LATER2,
    );
    let ops = app.query("operations", json!({ "scope": target }));
    assert_eq!(
        find_operation(&ops, "msg-3").unwrap()["state"],
        json!({ "ready": {} })
    );

    let no_preset = config(Some("model-a"), Some("high"), None);
    let target2 = scope("session-2");
    let preset = config(Some("model-a"), Some("high"), Some("workspace-write"));
    app.ok(select_command(target2.clone(), "s2", preset.clone()), BASE);
    app.ok(
        queue_command(target2.clone(), "m2", "draft-b", "no preset", preset),
        SOON,
    );
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target2,
                "configuration": no_preset,
                "permissionChange": { "knownUpgrade": {} },
                "operationId": "s2-upgrade"
            }),
        ),
        LATER,
    );
    let ops2 = app.query("operations", json!({ "scope": target2 }));
    // knownUpgrade never pauses; changing away from workspace-write is recorded.
    assert_eq!(
        find_operation(&ops2, "m2").unwrap()["state"],
        json!({ "ready": {} })
    );
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target2,
                "configuration": no_preset,
                "permissionChange": { "knownDowngrade": {} },
                "operationId": "s2-downgrade"
            }),
        ),
        LATER2,
    );
    let ops2 = app.query("operations", json!({ "scope": target2 }));
    let m2 = find_operation(&ops2, "m2").unwrap();
    assert_eq!(
        m2["state"],
        json!({
            "paused": {
                "_0": {
                    "permissionDowngraded": {
                        "expected": "workspace-write"
                    }
                }
            }
        })
    );
}

#[test]
fn record_selection_pending_verification_and_scope_checks() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let intended = config(Some("model-a"), Some("high"), Some("danger-full-access"));
    let intent = app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": intended,
                "permissionChange": { "pendingVerification": {} },
                "expectedRevision": "revision-local",
                "operationId": "set-1"
            }),
        ),
        BASE,
    );
    assert_eq!(
        intent["permissionChange"],
        json!({ "pendingVerification": {} })
    );
    let settings = app_operation(&app, &target, "set-1").unwrap();
    assert_eq!(
        settings["state"],
        json!({ "paused": { "_0": { "permissionVerificationRequired": {} } } })
    );

    let before = app.journal_value();
    let (code, _) = app.err(
        select_command(scope("   "), "set-2", intended.clone()),
        SOON,
    );
    assert_eq!(code, "invalidScope");
    assert_eq!(app.journal_value(), before);

    let (code, _) = app.err(
        queue_command(scope(""), "msg-1", "draft-a", "x", intended),
        SOON,
    );
    assert_eq!(code, "invalidScope");
}

#[test]
fn queue_message_validation_dependencies_and_drafts() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let authority = default_config();

    let before = app.journal_value();
    let (code, _) = app.err(
        queue_command(
            target.clone(),
            "msg-empty",
            "draft-a",
            "",
            authority.clone(),
        ),
        BASE,
    );
    assert_eq!(code, "emptyMessage");
    assert_eq!(app.journal_value(), before);

    let (code, _) = app.err(
        cmd(
            "queueMessage",
            json!({
                "scope": target,
                "text": "x",
                "expectedRevision": "   ",
                "expectedTurnConfig": authority,
                "operationId": "msg-rev",
                "draftId": "draft-a"
            }),
        ),
        BASE,
    );
    assert_eq!(code, "revisionMissing");

    // Ordinary send without an intent uses the authority snapshot.
    let message = app.ok(
        cmd(
            "queueMessage",
            json!({
                "scope": target,
                "text": "ordinary send",
                "expectedRevision": "18446744073709551615",
                "expectedTurnConfig": authority,
                "mode": "steer",
                "operationId": "msg-1",
                "draftId": "draft-a"
            }),
        ),
        BASE,
    );
    assert_eq!(message["operationID"], "msg-1");
    assert_eq!(message["draftID"], "draft-a");
    assert_eq!(message["snapshot"], authority);
    assert_eq!(message["dependsOn"], json!([]));
    assert_eq!(message["mode"], "steer");
    let op = app_operation(&app, &target, "msg-1").unwrap();
    assert_eq!(
        op["kind"],
        json!({
            "sendMessage": {
                "text": "ordinary send",
                "snapshot": authority,
                "expectedRevision": "18446744073709551615",
                "expectedTurnConfig": authority,
                "attachments": [],
                "mode": "steer"
            }
        })
    );
    assert_eq!(op["dependsOn"], json!([]));
    assert_eq!(op["state"], json!({ "ready": {} }));

    // Duplicate operation id and duplicate new draft id.
    let (code, _) = app.err(
        queue_command(
            target.clone(),
            "msg-1",
            "draft-b",
            "dup op",
            authority.clone(),
        ),
        SOON,
    );
    assert_eq!(code, "duplicateIdentity");
    let other_scope = scope("session-2");
    let (code, _) = app.err(
        queue_command(
            other_scope.clone(),
            "msg-2",
            "draft-a",
            "dup draft",
            authority.clone(),
        ),
        SOON,
    );
    assert_eq!(code, "duplicateIdentity");

    // Existing draft is preserved and updated; whitespace-only text is allowed.
    let updated = app.ok(
        queue_command(
            target.clone(),
            "msg-3",
            "ignored-new-draft",
            "   ",
            authority.clone(),
        ),
        SOON,
    );
    assert_eq!(updated["draftID"], "draft-a");
    let draft = app.query("draft", json!({ "scope": target }));
    assert_eq!(draft["text"], "   ");
    assert_eq!(draft["createdAt"], BASE);
    assert_eq!(draft["updatedAt"], SOON);

    // Existing draft from beginDraft keeps workspace/create id; snapshot comes
    // from the latest intent; dependencies start with the setting operation.
    let draft = begin_default(&mut app, "draft-1");
    let draft_scope = draft["scope"].clone();
    let queued = app.ok(
        queue_command(
            draft_scope.clone(),
            "draft-msg-1",
            "fresh-draft-id",
            "second prompt",
            default_config(),
        ),
        SOON,
    );
    assert_eq!(queued["draftID"], "draft-1");
    assert_eq!(queued["dependsOn"], json!(["draft-1-settings"]));
    let updated_draft = app.query("draft", json!({ "scope": draft_scope }));
    assert_eq!(updated_draft["id"], "draft-1");
    assert_eq!(updated_draft["workspacePath"], "/workspace");
    assert_eq!(updated_draft["createOperationID"], "draft-1-create");
    assert_eq!(updated_draft["createdAt"], BASE);
    assert_eq!(updated_draft["updatedAt"], SOON);
    assert_eq!(updated_draft["text"], "second prompt");

    // A completed create operation contributes a dependency after the setting.
    let bound = app.ok(
        cmd(
            "bindDraft",
            json!({
                "draftId": "draft-1",
                "targetScope": scope("session-bound")
            }),
        ),
        LATER,
    );
    let bound_scope = bound["scope"].clone();
    // Complete the create op after binding.
    app.ok(
        prepare_command(bound_scope.clone(), "draft-1-create"),
        LATER,
    );
    app.ok(
        host_result_command(
            bound_scope.clone(),
            "draft-1-create",
            json!({ "accepted": {} }),
        ),
        LATER,
    );
    app.ok(
        host_result_command(
            bound_scope.clone(),
            "draft-1-create",
            json!({ "completed": {} }),
        ),
        LATER,
    );
    // The intent's setting operation became paused? No, create completion does
    // not change the settings op. Queue a message now.
    let queued = app.ok(
        queue_command(
            bound_scope.clone(),
            "bound-msg",
            "draft-ignored",
            "after create",
            default_config(),
        ),
        LATER2,
    );
    assert_eq!(
        queued["dependsOn"],
        json!(["draft-1-settings", "draft-1-create"])
    );

    // Failed dependencies are reported with the dependency id in errorId.
    let failed_scope = scope("session-failed");
    app.ok(
        select_command(failed_scope.clone(), "failed-settings", default_config()),
        BASE,
    );
    app.ok(
        queue_command(
            failed_scope.clone(),
            "failed-msg",
            "draft-f",
            "waiting",
            default_config(),
        ),
        SOON,
    );
    app.ok(
        cancel_command(failed_scope.clone(), "failed-settings"),
        LATER,
    );
    let (code, id) = app.err(
        queue_command(
            failed_scope.clone(),
            "failed-msg-2",
            "draft-f",
            "after cancel",
            default_config(),
        ),
        LATER,
    );
    assert_eq!(code, "dependencyFailed");
    assert_eq!(id.as_deref(), Some("failed-settings"));

    let rejected_scope = scope("session-rejected");
    app.ok(
        select_command(rejected_scope.clone(), "rej-settings", default_config()),
        BASE,
    );
    app.ok(
        prepare_command(rejected_scope.clone(), "rej-settings"),
        SOON,
    );
    app.ok(
        host_result_command(
            rejected_scope.clone(),
            "rej-settings",
            json!({ "rejected": { "reason": "no" } }),
        ),
        SOON,
    );
    let (code, id) = app.err(
        queue_command(
            rejected_scope.clone(),
            "rej-msg",
            "draft-r",
            "blocked",
            default_config(),
        ),
        LATER,
    );
    assert_eq!(code, "dependencyFailed");
    assert_eq!(id.as_deref(), Some("rej-settings"));

    let conflict_scope = scope("session-conflict-dep");
    app.ok(
        select_command(conflict_scope.clone(), "conf-settings", default_config()),
        BASE,
    );
    app.ok(
        prepare_command(conflict_scope.clone(), "conf-settings"),
        SOON,
    );
    app.ok(
        host_result_command(
            conflict_scope.clone(),
            "conf-settings",
            json!({ "conflict": { "_0": { "reason": "changed" } } }),
        ),
        SOON,
    );
    let (code, id) = app.err(
        queue_command(
            conflict_scope.clone(),
            "conf-msg",
            "draft-c",
            "blocked",
            default_config(),
        ),
        LATER,
    );
    assert_eq!(code, "dependencyFailed");
    assert_eq!(id.as_deref(), Some("conf-settings"));
}

fn cancel_command(scope_value: Value, operation_id: &str) -> Value {
    cmd(
        "cancel",
        json!({ "scope": scope_value, "operationId": operation_id }),
    )
}

// ---------------------------------------------------------------------------
// prepareSubmission / confirmation / recovery
// ---------------------------------------------------------------------------

#[test]
fn prepare_submission_settings_resolution_and_conflict_mutation() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let authority = default_config();

    // Ordinary send prepares directly.
    let message = app.ok(
        queue_command(
            target.clone(),
            "msg-plain",
            "draft-a",
            "plain",
            authority.clone(),
        ),
        BASE,
    );
    assert_eq!(message["dependsOn"], json!([]));
    let prepared = app.ok(prepare_command(target.clone(), "msg-plain"), SOON);
    assert_eq!(prepared["state"], json!({ "submitting": {} }));
    assert_eq!(prepared["submissionCount"], 1);
    assert_eq!(prepared["updatedAt"], SOON);
    assert!(prepared.get("confirmedAt").is_none());
    let (code, _) = app.err(prepare_command(target.clone(), "msg-plain"), SOON);
    assert_eq!(code, "responsePending");

    // Completed settings dependency advances revision and freezes snapshot.
    let target = scope("session-settings");
    let selected = config(Some("model-a"), Some("high"), Some("workspace-write"));
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": selected,
                "expectedRevision": "revision-old",
                "operationId": "set-1"
            }),
        ),
        BASE,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-1",
            "draft-s",
            "after settings",
            selected.clone(),
        ),
        SOON,
    );
    let operations = app.query("operations", json!({ "scope": target }));
    assert_eq!(
        find_operation(&operations, "msg-1").unwrap()["dependsOn"],
        json!(["set-1"])
    );
    let (code, id) = app.err(prepare_command(target.clone(), "msg-1"), SOON);
    assert_eq!(code, "dependencyNotComplete");
    assert_eq!(id.as_deref(), Some("set-1"));

    app.ok(prepare_command(target.clone(), "set-1"), SOON);
    app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": target,
                "operationId": "set-1",
                "configuration": selected,
                "revision": "revision-confirmed"
            }),
        ),
        SOON,
    );
    let prepared = app.ok(prepare_command(target.clone(), "msg-1"), LATER);
    assert_eq!(
        prepared["kind"]["sendMessage"]["expectedRevision"],
        "revision-confirmed"
    );
    assert_eq!(prepared["kind"]["sendMessage"]["snapshot"], selected);
    assert_eq!(
        prepared["kind"]["sendMessage"]["expectedTurnConfig"],
        selected
    );
    assert_eq!(prepared["submissionCount"], 1);

    // Nil intended fields accept observed host defaults.
    let target = scope("session-nil-fields");
    let intended = config(None, None, None);
    let observed = config(
        Some("host-default-model"),
        Some("medium"),
        Some("read-only"),
    );
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": intended,
                "expectedRevision": "revision-old",
                "operationId": "set-nil"
            }),
        ),
        BASE,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-nil",
            "draft-n",
            "use remote defaults",
            intended,
        ),
        SOON,
    );
    app.ok(prepare_command(target.clone(), "set-nil"), SOON);
    app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": target,
                "operationId": "set-nil",
                "configuration": observed,
                "revision": "revision-observed"
            }),
        ),
        SOON,
    );
    let prepared = app.ok(prepare_command(target.clone(), "msg-nil"), LATER);
    assert_eq!(prepared["kind"]["sendMessage"]["snapshot"], observed);
    assert_eq!(
        prepared["kind"]["sendMessage"]["expectedTurnConfig"],
        observed
    );
    assert_eq!(
        prepared["kind"]["sendMessage"]["expectedRevision"],
        "revision-observed"
    );

    // Mismatched settings dependency mutates the journal into a conflict even
    // though the command reports settingsDependencyConflict.
    let target = scope("session-conflict");
    let expected = config(Some("model-a"), Some("high"), Some("workspace-write"));
    let observed_conflict = config(Some("model-b"), Some("high"), Some("workspace-write"));
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": expected,
                "expectedRevision": "revision-old",
                "operationId": "set-c"
            }),
        ),
        BASE,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-c",
            "draft-c",
            "conflicting settings",
            expected.clone(),
        ),
        SOON,
    );
    app.ok(prepare_command(target.clone(), "set-c"), SOON);
    app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": target,
                "operationId": "set-c",
                "configuration": observed_conflict,
                "revision": "revision-observed"
            }),
        ),
        SOON,
    );
    let envelope = app.raw(prepare_command(target.clone(), "msg-c"), LATER);
    assert_eq!(envelope["error"], "settingsDependencyConflict");
    assert_eq!(envelope["result"], Value::Null);
    assert!(envelope.get("errorId").is_none());
    let message = journal_operation(&envelope["journal"], "msg-c");
    assert_eq!(
        message["state"],
        json!({
            "conflict": {
                "_0": {
                    "reason": "SETTINGS_DEPENDENCY_CHANGED",
                    "expectedRevision": "revision-1",
                    "observedRevision": "revision-observed",
                    "expectedConfiguration": expected,
                    "observedConfiguration": observed_conflict
                }
            }
        })
    );
    assert_eq!(message["updatedAt"], LATER);
    assert_eq!(restore_json_from_envelope(&envelope), envelope["journal"]);
    let (code, _) = app.err(prepare_command(target.clone(), "msg-c"), LATER);
    assert_eq!(code, "operationNotReady");

    // A restored sendMessage with a missing/blank expectedRevision fails with
    // revisionMissing at prepare time.
    let blank_scope = scope("session-blank-revision");
    app.ok(
        queue_command(
            blank_scope.clone(),
            "msg-blank",
            "draft-b",
            "blank revision",
            default_config(),
        ),
        BASE,
    );
    let mut journal = app.journal_value();
    let operations = journal["operations"].as_array_mut().unwrap();
    let blank = operations
        .iter_mut()
        .find(|operation| operation["id"] == "msg-blank")
        .unwrap();
    blank["kind"]["sendMessage"]
        .as_object_mut()
        .unwrap()
        .remove("expectedRevision");
    let text = serde_json::to_string(&journal).unwrap();
    let mut blank_app = TestApp::from_journal(&text);
    let (code, _) = blank_app.err(prepare_command(blank_scope.clone(), "msg-blank"), BASE);
    assert_eq!(code, "revisionMissing");

    let mut journal = app.journal_value();
    let operations = journal["operations"].as_array_mut().unwrap();
    let blank = operations
        .iter_mut()
        .find(|operation| operation["id"] == "msg-blank")
        .unwrap();
    blank["kind"]["sendMessage"]["expectedRevision"] = json!("   ");
    let text = serde_json::to_string(&journal).unwrap();
    let mut blank_app = TestApp::from_journal(&text);
    let (code, _) = blank_app.err(prepare_command(blank_scope, "msg-blank"), BASE);
    assert_eq!(code, "revisionMissing");
}

#[test]
fn prepare_submission_error_order_and_dependency_failures() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let authority = default_config();

    let (code, _) = app.err(prepare_command(target.clone(), "missing"), BASE);
    assert_eq!(code, "operationNotFound");
    let (code, _) = app.err(prepare_command(scope(""), "missing"), BASE);
    assert_eq!(code, "invalidScope");

    // Scope mismatch when id exists under another scope.
    app.ok(
        queue_command(target.clone(), "msg-1", "draft-a", "x", authority.clone()),
        BASE,
    );
    let (code, _) = app.err(prepare_command(scope("session-other"), "msg-1"), BASE);
    assert_eq!(code, "scopeMismatch");

    // Draft scope rejects non-create before state checks.
    let draft = begin_default(&mut app, "draft-1");
    let draft_scope = draft["scope"].clone();
    let (code, _) = app.err(
        prepare_command(draft_scope.clone(), "draft-1-settings"),
        BASE,
    );
    assert_eq!(code, "operationNotReady");
    app.ok(prepare_command(draft_scope.clone(), "draft-1-create"), BASE);
    assert_eq!(
        app.ok(
            host_result_command(
                draft_scope.clone(),
                "draft-1-create",
                json!({ "accepted": {} })
            ),
            BASE
        ),
        Value::Null
    );
    assert_eq!(
        app.ok(
            host_result_command(
                draft_scope.clone(),
                "draft-1-create",
                json!({ "completed": {} })
            ),
            BASE
        ),
        Value::Null
    );

    // A rejected settings dependency reports dependencyFailed.
    let target2 = scope("session-cancel-dep");
    app.ok(select_command(target2.clone(), "s1", authority), BASE);
    app.ok(
        queue_command(target2.clone(), "m1", "d1", "x", default_config()),
        BASE,
    );
    app.ok(prepare_command(target2.clone(), "s1"), SOON);
    app.ok(
        host_result_command(
            target2.clone(),
            "s1",
            json!({ "rejected": { "reason": "no" } }),
        ),
        SOON,
    );
    let (code, id) = app.err(prepare_command(target2.clone(), "m1"), SOON);
    assert_eq!(code, "dependencyFailed");
    assert_eq!(id.as_deref(), Some("s1"));

    // Paused dependency is not complete.
    let target3 = scope("session-paused-dep");
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target3,
                "configuration": default_config(),
                "permissionChange": { "pendingVerification": {} },
                "operationId": "sp"
            }),
        ),
        BASE,
    );
    app.ok(
        queue_command(target3.clone(), "mp", "dp", "x", default_config()),
        BASE,
    );
    let (code, id) = app.err(prepare_command(target3.clone(), "mp"), SOON);
    assert_eq!(code, "dependencyNotComplete");
    assert_eq!(id.as_deref(), Some("sp"));

    // Attachments are checked before dependency completeness.
    let target4 = scope("session-att-order");
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target4,
                "configuration": default_config(),
                "permissionChange": { "pendingVerification": {} },
                "operationId": "s4"
            }),
        ),
        BASE,
    );
    app.ok(
        cmd(
            "queueMessage",
            json!({
                "scope": target4,
                "text": "",
                "expectedRevision": "rev",
                "expectedTurnConfig": default_config(),
                "attachments": [attachment("a1", "image", pending_upload())],
                "operationId": "m4",
                "draftId": "d4"
            }),
        ),
        BASE,
    );
    let (code, _) = app.err(prepare_command(target4.clone(), "m4"), SOON);
    assert_eq!(code, "attachmentsNotUploaded");
}

#[test]
fn stale_confirmation_and_recover_unsubmitted() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let selected = default_config();
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": selected,
                "operationId": "set-1"
            }),
        ),
        BASE,
    );
    app.ok(prepare_command(target.clone(), "set-1"), BASE);
    app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": target,
                "operationId": "set-1",
                "configuration": selected,
                "revision": "revision-confirmed"
            }),
        ),
        BASE,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-1",
            "draft-a",
            "later",
            selected.clone(),
        ),
        BASE,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-2",
            "draft-a",
            "also later",
            selected.clone(),
        ),
        BASE,
    );

    assert_eq!(app.ok(bare("recoverUnsubmitted"), BEFORE_24H), json!([]));
    // prepareSubmission mutates to awaitingConfirmation and still throws.
    let envelope = app.raw(prepare_command(target.clone(), "msg-1"), AFTER_24H);
    assert_eq!(envelope["error"], "confirmationRequired");
    assert_eq!(envelope["result"], Value::Null);
    assert!(envelope.get("errorId").is_none());
    let op = journal_operation(&envelope["journal"], "msg-1");
    assert_eq!(
        op["state"],
        json!({ "awaitingConfirmation": { "_0": { "unsubmittedLongerThan24Hours": {} } } })
    );
    assert_eq!(op["updatedAt"], AFTER_24H);
    assert_eq!(restore_json_from_envelope(&envelope), envelope["journal"]);

    let (code, _) = app.err(prepare_command(target.clone(), "msg-1"), AFTER_24H);
    assert_eq!(code, "confirmationRequired");

    // Settings are never stale.
    let other = scope("session-settings-stale");
    app.ok(
        select_command(other.clone(), "old-settings", selected.clone()),
        BASE,
    );
    let prepared = app.ok(prepare_command(other.clone(), "old-settings"), AFTER_24H);
    assert_eq!(prepared["state"], json!({ "submitting": {} }));

    // recover updates only stale unsubmitted messages.
    let stale = app.ok(bare("recoverUnsubmitted"), AFTER_24H);
    assert_eq!(stale, json!(["msg-1", "msg-2"]));
    let ops = app.query("operations", json!({ "scope": target }));
    let msg1 = find_operation(&ops, "msg-1").unwrap();
    assert_eq!(
        msg1["state"],
        json!({ "awaitingConfirmation": { "_0": { "unsubmittedLongerThan24Hours": {} } } })
    );
    assert_eq!(msg1["updatedAt"], AFTER_24H);
    let msg2 = find_operation(&ops, "msg-2").unwrap();
    assert_eq!(
        msg2["state"],
        json!({ "awaitingConfirmation": { "_0": { "unsubmittedLongerThan24Hours": {} } } })
    );

    // confirmUnsubmitted requires awaitingConfirmation.
    let (code, _) = app.err(
        cmd(
            "confirmUnsubmitted",
            json!({ "scope": target, "operationId": "set-1" }),
        ),
        AFTER_24H,
    );
    assert_eq!(code, "operationNotReady");
    let confirmed = app.ok(
        cmd(
            "confirmUnsubmitted",
            json!({ "scope": target, "operationId": "msg-1" }),
        ),
        AFTER_24H,
    );
    assert_eq!(confirmed["state"], json!({ "ready": {} }));
    assert_eq!(confirmed["confirmedAt"], AFTER_24H);
    assert_eq!(confirmed["updatedAt"], AFTER_24H);
    assert_eq!(confirmed["submissionCount"], 0);

    let (code, _) = app.err(
        cmd(
            "confirmUnsubmitted",
            json!({ "scope": target, "operationId": "msg-1" }),
        ),
        AFTER_24H,
    );
    assert_eq!(code, "operationNotReady");

    // confirmedAt excludes a message from recovery even before resubmission.
    assert_eq!(
        app.ok(bare("recoverUnsubmitted"), AFTER_24H),
        json!(["msg-2"]),
        "already awaiting msg-2 is still unsubmitted; msg-1 is confirmed"
    );
    let ops = app.query("operations", json!({ "scope": target }));
    assert_eq!(
        find_operation(&ops, "msg-2").unwrap()["updatedAt"],
        AFTER_24H
    );

    // prepare clears confirmedAt and increments submissionCount.
    let prepared = app.ok(prepare_command(target.clone(), "msg-1"), AFTER_24H);
    assert_eq!(prepared["state"], json!({ "submitting": {} }));
    assert_eq!(prepared["submissionCount"], 1);
    assert!(prepared.get("confirmedAt").is_none());

    // Confirmed message whose settings dependency is still incomplete still
    // fails dependencies after the stale gate is bypassed.
    let dep_scope = scope("session-stale-dep");
    app.ok(
        select_command(dep_scope.clone(), "dep-settings", selected.clone()),
        BASE,
    );
    app.ok(
        queue_command(dep_scope.clone(), "dep-msg", "dep-draft", "later", selected),
        BASE,
    );
    let stale = app.ok(bare("recoverUnsubmitted"), AFTER_24H);
    assert_eq!(stale, json!(["msg-2", "dep-msg"]));
    app.ok(
        cmd(
            "confirmUnsubmitted",
            json!({ "scope": dep_scope, "operationId": "dep-msg" }),
        ),
        AFTER_24H,
    );
    let (code, id) = app.err(prepare_command(dep_scope.clone(), "dep-msg"), AFTER_24H);
    assert_eq!(code, "dependencyNotComplete");
    assert_eq!(id.as_deref(), Some("dep-settings"));
    let settings = app.ok(
        prepare_command(dep_scope.clone(), "dep-settings"),
        AFTER_24H,
    );
    assert_eq!(settings["state"], json!({ "submitting": {} }));
}

#[test]
fn recover_unsubmitted_boundary_order_and_states() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let authority = default_config();

    app.ok(
        queue_command(target.clone(), "m1", "d1", "one", authority.clone()),
        BASE,
    );
    app.ok(
        queue_command(target.clone(), "m2", "d1", "two", authority.clone()),
        BASE,
    );
    // Boundary: 23h59m59s is not stale.
    assert_eq!(app.ok(bare("recoverUnsubmitted"), BEFORE_24H), json!([]));
    // Exactly 24h is stale.
    assert_eq!(
        app.ok(bare("recoverUnsubmitted"), AFTER_24H),
        json!(["m1", "m2"])
    );
    let ops = app.query("operations", json!({ "scope": target }));
    assert_eq!(find_operation(&ops, "m1").unwrap()["updatedAt"], AFTER_24H);

    // Already awaiting messages are returned again on a later recovery.
    app.ok(bare("recoverUnsubmitted"), AFTER_24H_PLUS_HOUR);
    let ops = app.query("operations", json!({ "scope": target }));
    assert_eq!(
        find_operation(&ops, "m1").unwrap()["updatedAt"],
        AFTER_24H_PLUS_HOUR
    );

    // Confirm then prepare m1: no longer unsubmitted.
    app.ok(
        cmd(
            "confirmUnsubmitted",
            json!({ "scope": target, "operationId": "m1" }),
        ),
        AFTER_24H_PLUS_HOUR,
    );
    app.ok(prepare_command(target.clone(), "m1"), AFTER_24H_PLUS_HOUR);
    assert_eq!(
        app.ok(bare("recoverUnsubmitted"), AFTER_24H_PLUS_HOUR),
        json!(["m2"])
    );

    // Paused messages are unsubmitted and become awaitingConfirmation.
    let paused_scope = scope("session-paused");
    let high = config(Some("model-a"), Some("high"), Some("danger-full-access"));
    let low = config(Some("model-a"), Some("high"), Some("workspace-write"));
    app.ok(
        select_command(paused_scope.clone(), "ps", high.clone()),
        BASE,
    );
    app.ok(
        queue_command(paused_scope.clone(), "pm", "pd", "x", high),
        BASE,
    );
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": paused_scope,
                "configuration": low,
                "permissionChange": { "knownDowngrade": {} },
                "operationId": "ps-low"
            }),
        ),
        SOON,
    );
    let stale = app.ok(bare("recoverUnsubmitted"), AFTER_24H);
    assert!(stale.as_array().unwrap().iter().any(|id| id == "pm"));
    let ops = app.query("operations", json!({ "scope": paused_scope }));
    let pm = find_operation(&ops, "pm").unwrap();
    assert_eq!(
        pm["state"],
        json!({ "awaitingConfirmation": { "_0": { "unsubmittedLongerThan24Hours": {} } } })
    );
    // Settings were never stale; updateSettings ops are excluded.
    assert!(!stale
        .as_array()
        .unwrap()
        .iter()
        .any(|id| id == "ps" || id == "ps-low"));

    // Non-unsubmitted messages are excluded: submitted, completed, rejected,
    // canceled, conflict.
    let states_scope = scope("session-states");
    for (index, id) in ["sub", "done", "rej", "cancel", "conf"].iter().enumerate() {
        app.ok(
            queue_command(
                states_scope.clone(),
                id,
                "draft-states",
                &format!("message {index}"),
                authority.clone(),
            ),
            BASE,
        );
    }
    app.ok(prepare_command(states_scope.clone(), "sub"), SOON);
    app.ok(prepare_command(states_scope.clone(), "done"), SOON);
    app.ok(
        host_result_command(states_scope.clone(), "done", json!({ "accepted": {} })),
        SOON,
    );
    app.ok(
        host_result_command(states_scope.clone(), "done", json!({ "completed": {} })),
        SOON,
    );
    app.ok(prepare_command(states_scope.clone(), "rej"), SOON);
    app.ok(
        host_result_command(
            states_scope.clone(),
            "rej",
            json!({ "rejected": { "reason": "no" } }),
        ),
        SOON,
    );
    app.ok(cancel_command(states_scope.clone(), "cancel"), SOON);
    app.ok(prepare_command(states_scope.clone(), "conf"), SOON);
    app.ok(
        host_result_command(
            states_scope.clone(),
            "conf",
            json!({ "conflict": { "_0": { "reason": "conflict" } } }),
        ),
        SOON,
    );
    let stale = app.ok(bare("recoverUnsubmitted"), AFTER_24H);
    assert!(!stale.as_array().unwrap().iter().any(|id| id == "sub"
        || id == "done"
        || id == "rej"
        || id == "cancel"
        || id == "conf"));
}

// ---------------------------------------------------------------------------
// Host results, settings completion, attachments
// ---------------------------------------------------------------------------

#[test]
fn host_result_transitions_and_scope_guards() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let authority = default_config();

    // Ready cannot receive host results.
    app.ok(
        queue_command(target.clone(), "ready-msg", "d1", "x", authority.clone()),
        BASE,
    );
    for result in [
        json!({ "accepted": {} }),
        json!({ "executing": {} }),
        json!({ "completed": {} }),
        json!({ "rejected": { "reason": "no" } }),
        json!({ "responseLost": {} }),
        json!({ "conflict": { "_0": { "reason": "c" } } }),
    ] {
        let (code, id) = app.err(
            host_result_command(target.clone(), "ready-msg", result),
            SOON,
        );
        assert_eq!(code, "operationNotReady");
        assert_eq!(id, None);
    }

    // Missing id / scope mismatch.
    let (code, _) = app.err(
        host_result_command(target.clone(), "missing", json!({ "accepted": {} })),
        SOON,
    );
    assert_eq!(code, "operationNotFound");
    let (code, _) = app.err(
        host_result_command(scope("other"), "ready-msg", json!({ "accepted": {} })),
        SOON,
    );
    assert_eq!(code, "scopeMismatch");
    let (code, _) = app.err(
        host_result_command(scope(""), "ready-msg", json!({ "accepted": {} })),
        SOON,
    );
    assert_eq!(code, "invalidScope");

    // submitting -> accepted -> executing -> completed -> completed
    app.ok(
        queue_command(target.clone(), "chain", "d1", "x", authority.clone()),
        BASE,
    );
    app.ok(prepare_command(target.clone(), "chain"), BASE);
    let accepted = app.ok(
        host_result_command(target.clone(), "chain", json!({ "accepted": {} })),
        SOON,
    );
    assert_eq!(accepted, Value::Null);
    let op = app_operation(&app, &target, "chain").unwrap();
    assert_eq!(op["state"], json!({ "accepted": {} }));
    assert_eq!(op["updatedAt"], SOON);
    assert_eq!(op["submissionCount"], 1);
}

// Re-write transition assertions with fresh states for clarity.
#[test]
fn host_result_state_machine_and_cascade() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let authority = default_config();

    // accepted -> executing -> completed; completed repeats.
    app.ok(
        queue_command(target.clone(), "m1", "d1", "x", authority.clone()),
        BASE,
    );
    app.ok(prepare_command(target.clone(), "m1"), BASE);
    app.ok(
        host_result_command(target.clone(), "m1", json!({ "accepted": {} })),
        SOON,
    );
    let op = app_operation(&app, &target, "m1").unwrap();
    assert_eq!(op["state"], json!({ "accepted": {} }));
    app.ok(
        host_result_command(target.clone(), "m1", json!({ "executing": {} })),
        SOON,
    );
    app.ok(
        host_result_command(target.clone(), "m1", json!({ "completed": {} })),
        SOON,
    );
    let op = app_operation(&app, &target, "m1").unwrap();
    assert_eq!(op["state"], json!({ "completed": {} }));
    let (code, _) = app.err(
        host_result_command(target.clone(), "m1", json!({ "accepted": {} })),
        SOON,
    );
    assert_eq!(code, "terminalOperation");
    let (code, _) = app.err(prepare_command(target.clone(), "m1"), SOON);
    assert_eq!(code, "terminalOperation");
    // completed -> completed is idempotently allowed.
    app.ok(
        host_result_command(target.clone(), "m1", json!({ "completed": {} })),
        SOON,
    );

    // responseLost -> awaitingQuery; awaitingQuery permits query-only updates
    // and rejects direct completion.
    app.ok(
        queue_command(target.clone(), "m2", "d1", "x", authority.clone()),
        BASE,
    );
    app.ok(prepare_command(target.clone(), "m2"), BASE);
    app.ok(
        host_result_command(target.clone(), "m2", json!({ "responseLost": {} })),
        SOON,
    );
    let op = app_operation(&app, &target, "m2").unwrap();
    assert_eq!(op["state"], json!({ "awaitingQuery": {} }));
    let (code, _) = app.err(
        host_result_command(target.clone(), "m2", json!({ "completed": {} })),
        SOON,
    );
    assert_eq!(code, "responsePending");
    let (code, _) = app.err(prepare_command(target.clone(), "m2"), SOON);
    assert_eq!(code, "responsePending");
    // awaitingQuery -> executing allowed.
    app.ok(
        host_result_command(target.clone(), "m2", json!({ "executing": {} })),
        SOON,
    );
    // executing -> accepted is not allowed.
    let (code, _) = app.err(
        host_result_command(target.clone(), "m2", json!({ "accepted": {} })),
        SOON,
    );
    assert_eq!(code, "responsePending");
    // executing -> rejected allowed.
    app.ok(
        host_result_command(
            target.clone(),
            "m2",
            json!({ "rejected": { "reason": "host refused" } }),
        ),
        SOON,
    );
    let op = app_operation(&app, &target, "m2").unwrap();
    assert_eq!(
        op["state"],
        json!({ "rejected": { "reason": "host refused" } })
    );

    // rejected is not ready; prepare reports operationNotReady.
    let (code, _) = app.err(prepare_command(target.clone(), "m2"), SOON);
    assert_eq!(code, "operationNotReady");

    // Settings conflict cascades to bound unsubmitted messages, not to
    // submitted/canceled ones.
    let cascade_scope = scope("session-cascade");
    let selected = default_config();
    // A message queued before any selection has no intent binding.
    app.ok(
        queue_command(
            cascade_scope.clone(),
            "unbound",
            "db2",
            "three",
            selected.clone(),
        ),
        BASE,
    );
    app.ok(
        select_command(cascade_scope.clone(), "set", selected.clone()),
        BASE,
    );
    app.ok(
        queue_command(
            cascade_scope.clone(),
            "bound-ready",
            "db",
            "one",
            selected.clone(),
        ),
        BASE,
    );
    app.ok(
        queue_command(
            cascade_scope.clone(),
            "bound-canceled",
            "db",
            "two",
            selected.clone(),
        ),
        BASE,
    );
    app.ok(
        cancel_command(cascade_scope.clone(), "bound-canceled"),
        SOON,
    );
    app.ok(prepare_command(cascade_scope.clone(), "set"), LATER);
    let conflict = json!({
        "reason": "settings advanced",
        "expectedRevision": "revision-a",
        "observedRevision": "revision-b",
        "expectedConfiguration": default_config(),
        "observedConfiguration": config(Some("model-b"), Some("high"), Some("read-only"))
    });
    app.ok(
        host_result_command(
            cascade_scope.clone(),
            "set",
            json!({ "conflict": { "_0": conflict } }),
        ),
        LATER2,
    );
    let ops = app.query("operations", json!({ "scope": cascade_scope }));
    let set = find_operation(&ops, "set").unwrap();
    assert_eq!(set["state"], json!({ "conflict": { "_0": conflict } }));
    let ready = find_operation(&ops, "bound-ready").unwrap();
    assert_eq!(ready["state"], json!({ "conflict": { "_0": conflict } }));
    assert_eq!(ready["updatedAt"], LATER2);
    let canceled = find_operation(&ops, "bound-canceled").unwrap();
    assert_eq!(canceled["state"], json!({ "canceled": {} }));
    let unbound = find_operation(&ops, "unbound").unwrap();
    assert_eq!(unbound["state"], json!({ "ready": {} }));
    // A conflicted updateSettings repeats terminal? recordSettingsCompletion says terminal.
    let (code, _) = app.err(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": cascade_scope,
                "operationId": "set",
                "configuration": default_config(),
                "revision": "rev"
            }),
        ),
        LATER2,
    );
    assert_eq!(code, "terminalOperation");

    // recordSettingsCompletion guards and allowed states.
    let settings_scope = scope("session-settings-rules");
    app.ok(
        select_command(settings_scope.clone(), "s-ready", default_config()),
        BASE,
    );
    let (code, _) = app.err(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": settings_scope,
                "operationId": "s-ready",
                "configuration": default_config(),
                "revision": "  "
            }),
        ),
        BASE,
    );
    assert_eq!(code, "revisionMissing");
    let (code, _) = app.err(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": settings_scope,
                "operationId": "s-ready",
                "configuration": default_config(),
                "revision": "rev"
            }),
        ),
        BASE,
    );
    assert_eq!(code, "operationNotReady");
    let (code, _) = app.err(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": settings_scope,
                "operationId": "missing",
                "configuration": default_config(),
                "revision": "rev"
            }),
        ),
        BASE,
    );
    assert_eq!(code, "operationNotFound");
    let (code, _) = app.err(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": scope("other"),
                "operationId": "s-ready",
                "configuration": default_config(),
                "revision": "rev"
            }),
        ),
        BASE,
    );
    assert_eq!(code, "scopeMismatch");

    // Message op rejects settings completion; ready updateSettings rejects too.
    app.ok(
        queue_command(
            settings_scope.clone(),
            "plain-msg",
            "d-settings",
            "x",
            default_config(),
        ),
        BASE,
    );
    let (code, _) = app.err(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": settings_scope,
                "operationId": "plain-msg",
                "configuration": default_config(),
                "revision": "rev"
            }),
        ),
        BASE,
    );
    assert_eq!(code, "operationNotReady");

    // Submitting -> completed allowed; completed again allowed.
    app.ok(prepare_command(settings_scope.clone(), "s-ready"), SOON);
    let completed = app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": settings_scope,
                "operationId": "s-ready",
                "configuration": default_config(),
                "revision": "rev-1"
            }),
        ),
        SOON,
    );
    assert_eq!(completed["state"], json!({ "completed": {} }));
    assert_eq!(
        completed["kind"]["updateSettings"]["expectedRevision"],
        "rev-1"
    );
    assert_eq!(completed["updatedAt"], SOON);
    assert_eq!(completed["submissionCount"], 1);
    app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": settings_scope,
                "operationId": "s-ready",
                "configuration": config(Some("model-z"), Some("low"), Some("read-only")),
                "revision": "rev-2"
            }),
        ),
        LATER,
    );

    // Canceled settings op is terminal for settings completion.
    let canceled_scope = scope("session-settings-canceled");
    app.ok(
        select_command(canceled_scope.clone(), "s-cancel", default_config()),
        BASE,
    );
    app.ok(cancel_command(canceled_scope.clone(), "s-cancel"), SOON);
    let (code, _) = app.err(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": canceled_scope,
                "operationId": "s-cancel",
                "configuration": default_config(),
                "revision": "rev"
            }),
        ),
        SOON,
    );
    assert_eq!(code, "terminalOperation");
}

#[test]
fn attachment_upload_states_and_guards() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let authority = default_config();
    let local = attachment("local-1", "image", pending_upload());
    let message = app.ok(
        cmd(
            "queueMessage",
            json!({
                "scope": target,
                "text": "",
                "expectedRevision": "revision-1",
                "expectedTurnConfig": authority,
                "attachments": [local],
                "operationId": "msg-att",
                "draftId": "draft-att"
            }),
        ),
        BASE,
    );
    assert_eq!(message["attachments"], json!([local]));
    let (code, _) = app.err(prepare_command(target.clone(), "msg-att"), BASE);
    assert_eq!(code, "attachmentsNotUploaded");

    let (code, _) = app.err(
        cmd(
            "markAttachmentUploading",
            json!({ "scope": scope(""), "messageId": "msg-att", "attachmentId": "local-1" }),
        ),
        BASE,
    );
    assert_eq!(code, "invalidScope");
    let (code, _) = app.err(
        cmd(
            "markAttachmentUploading",
            json!({ "scope": target, "messageId": "missing", "attachmentId": "local-1" }),
        ),
        BASE,
    );
    assert_eq!(code, "operationNotFound");
    let other_scope = scope("session-2");
    let (code, _) = app.err(
        cmd(
            "markAttachmentUploading",
            json!({ "scope": other_scope, "messageId": "msg-att", "attachmentId": "local-1" }),
        ),
        BASE,
    );
    assert_eq!(code, "operationNotFound");
    let (code, _) = app.err(
        cmd(
            "markAttachmentUploading",
            json!({ "scope": target, "messageId": "msg-att", "attachmentId": "missing" }),
        ),
        BASE,
    );
    assert_eq!(code, "attachmentNotFound");

    // Non-message operation yields attachmentNotFound.
    app.ok(
        select_command(target.clone(), "set-att", authority.clone()),
        BASE,
    );
    let (code, _) = app.err(
        cmd(
            "markAttachmentUploading",
            json!({ "scope": target, "messageId": "set-att", "attachmentId": "local-1" }),
        ),
        BASE,
    );
    assert_eq!(code, "attachmentNotFound");

    let uploading = app.ok(
        cmd(
            "markAttachmentUploading",
            json!({ "scope": target, "messageId": "msg-att", "attachmentId": "local-1" }),
        ),
        SOON,
    );
    assert_eq!(
        uploading["kind"]["sendMessage"]["attachments"][0]["upload"],
        json!({ "uploading": {} })
    );
    assert_eq!(uploading["updatedAt"], SOON);
    assert_eq!(
        uploading["kind"]["sendMessage"]["attachments"][0]["localReference"],
        local["localReference"]
    );

    // Kind mismatch on recordAttachmentUploaded is attachmentNotFound.
    let before = app.journal_value();
    let (code, _) = app.err(
        cmd(
            "recordAttachmentUploaded",
            json!({
                "scope": target,
                "messageId": "msg-att",
                "attachmentId": "local-1",
                "ref": {
                    "attachmentId": "host-1",
                    "kind": "file",
                    "name": "local-1.png",
                    "mediaType": "image/png",
                    "byteSize": 42
                }
            }),
        ),
        SOON,
    );
    assert_eq!(code, "attachmentNotFound");
    assert_eq!(app.journal_value(), before);

    let (code, _) = app.err(
        cmd(
            "recordAttachmentUploaded",
            json!({
                "scope": target,
                "messageId": "missing",
                "attachmentId": "local-1",
                "ref": {
                    "attachmentId": "host-1",
                    "kind": "image",
                    "name": "local-1.png",
                    "mediaType": "image/png",
                    "byteSize": 42
                }
            }),
        ),
        SOON,
    );
    assert_eq!(code, "attachmentNotFound");

    let uploaded = app.ok(
        cmd(
            "recordAttachmentUploaded",
            json!({
                "scope": target,
                "messageId": "msg-att",
                "attachmentId": "local-1",
                "ref": {
                    "attachmentId": "host-1",
                    "kind": "image",
                    "name": "local-1.png",
                    "mediaType": "image/png",
                    "byteSize": 42
                }
            }),
        ),
        SOON,
    );
    assert_eq!(
        uploaded["kind"]["sendMessage"]["attachments"][0]["upload"],
        json!({ "uploaded": { "attachmentId": "host-1", "byteSize": 42 } })
    );

    let failed = app.ok(
        cmd(
            "recordAttachmentUploadFailure",
            json!({
                "scope": target,
                "messageId": "msg-att",
                "attachmentId": "local-1",
                "code": "UPLOAD_NETWORK"
            }),
        ),
        LATER,
    );
    assert_eq!(
        failed["kind"]["sendMessage"]["attachments"][0]["upload"],
        json!({ "failed": { "code": "UPLOAD_NETWORK" } })
    );
    assert_eq!(failed["updatedAt"], LATER);

    let (code, _) = app.err(
        cmd(
            "recordAttachmentUploadFailure",
            json!({
                "scope": target,
                "messageId": "missing",
                "attachmentId": "local-1",
                "code": "E"
            }),
        ),
        LATER,
    );
    assert_eq!(code, "operationNotFound");

    // Upload again, then prepare succeeds.
    app.ok(
        cmd(
            "recordAttachmentUploaded",
            json!({
                "scope": target,
                "messageId": "msg-att",
                "attachmentId": "local-1",
                "ref": {
                    "attachmentId": "host-1",
                    "kind": "image",
                    "name": "local-1.png",
                    "mediaType": "image/png",
                    "byteSize": 42
                }
            }),
        ),
        LATER,
    );
    let prepared = app.ok(prepare_command(target.clone(), "msg-att"), LATER2);
    assert_eq!(prepared["state"], json!({ "submitting": {} }));
    assert_eq!(
        prepared["kind"]["sendMessage"]["attachments"][0]["upload"],
        json!({ "uploaded": { "attachmentId": "host-1", "byteSize": 42 } })
    );

    // Round trip keeps the uploaded state.
    let restored = TestApp::from_journal(&app.journal);
    let op = app_operation(&restored, &target, "msg-att").unwrap();
    assert_eq!(
        op["kind"]["sendMessage"]["attachments"][0]["upload"],
        json!({ "uploaded": { "attachmentId": "host-1", "byteSize": 42 } })
    );
    assert_eq!(
        op["kind"]["sendMessage"]["attachments"][0]["localReference"],
        "Application Support/Attachments/local-1"
    );

    // Multiple attachments: one pending blocks prepare.
    let multi_scope = scope("session-multi-att");
    let att_a = attachment(
        "a",
        "image",
        json!({ "uploaded": { "attachmentId": "h-a", "byteSize": 1 } }),
    );
    let att_b = attachment("b", "file", pending_upload());
    app.ok(
        cmd(
            "queueMessage",
            json!({
                "scope": multi_scope,
                "text": "with files",
                "expectedRevision": "rev",
                "expectedTurnConfig": authority,
                "attachments": [att_a, att_b],
                "operationId": "msg-multi",
                "draftId": "draft-multi"
            }),
        ),
        BASE,
    );
    let (code, _) = app.err(prepare_command(multi_scope.clone(), "msg-multi"), SOON);
    assert_eq!(code, "attachmentsNotUploaded");
    app.ok(
        cmd(
            "recordAttachmentUploaded",
            json!({
                "scope": multi_scope,
                "messageId": "msg-multi",
                "attachmentId": "b",
                "ref": {
                    "attachmentId": "h-b",
                    "kind": "file",
                    "name": "local-1.png",
                    "mediaType": "image/png",
                    "byteSize": 7
                }
            }),
        ),
        SOON,
    );
    app.ok(prepare_command(multi_scope, "msg-multi"), SOON);
}

// ---------------------------------------------------------------------------
// Permission verification and resolution actions
// ---------------------------------------------------------------------------

#[test]
fn permission_verification_confirmed_and_conflict() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let intended = config(Some("model-a"), Some("high"), Some("danger-full-access"));
    let observed = config(Some("model-a"), Some("high"), Some("workspace-write"));

    let intent = app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": intended,
                "permissionChange": { "pendingVerification": {} },
                "expectedRevision": "revision-local",
                "operationId": "set-1"
            }),
        ),
        BASE,
    );
    assert_eq!(intent["generation"], 1);
    let message = app.ok(
        queue_command(
            target.clone(),
            "msg-1",
            "draft-a",
            "offline request",
            intended.clone(),
        ),
        SOON,
    );
    assert_eq!(message["dependsOn"], json!(["set-1"]));
    let (code, id) = app.err(prepare_command(target.clone(), "msg-1"), SOON);
    assert_eq!(code, "dependencyNotComplete");
    assert_eq!(id.as_deref(), Some("set-1"));

    let resolve = |scope_value: Value, generation: i64, verification: Value| {
        cmd(
            "resolvePermissionVerification",
            json!({
                "scope": scope_value,
                "generation": generation,
                "verification": verification
            }),
        )
    };
    let (code, _) = app.err(
        resolve(scope("other"), 1, json!({ "confirmedAtObserved": { "_0": { "configuration": observed, "revision": "rev" } } })),
        LATER,
    );
    assert_eq!(code, "intentNotFound");
    let (code, _) = app.err(
        resolve(target.clone(), 99, json!({ "confirmedAtObserved": { "_0": { "configuration": observed, "revision": "rev" } } })),
        LATER,
    );
    assert_eq!(code, "intentNotFound");
    let (code, _) = app.err(
        resolve(scope(""), 1, json!({ "confirmedAtObserved": { "_0": { "configuration": observed, "revision": "rev" } } })),
        LATER,
    );
    assert_eq!(code, "invalidScope");

    let result = app.ok(
        resolve(
            target.clone(),
            1,
            json!({
                "confirmedAtObserved": {
                    "_0": {
                        "configuration": observed,
                        "revision": "revision-observed",
                        "permissionGeneration": "permission-generation-2"
                    }
                }
            }),
        ),
        LATER,
    );
    assert_eq!(result, Value::Null);

    let ops = app.query("operations", json!({ "scope": target }));
    let settings = find_operation(&ops, "set-1").unwrap();
    assert_eq!(settings["state"], json!({ "completed": {} }));
    assert_eq!(
        settings["kind"],
        json!({
            "updateSettings": {
                "configuration": observed,
                "expectedRevision": "revision-observed"
            }
        })
    );
    assert_eq!(settings["updatedAt"], LATER);
    assert_eq!(settings["createdAt"], BASE);
    let message = find_operation(&ops, "msg-1").unwrap();
    assert_eq!(message["state"], json!({ "ready": {} }));
    assert_eq!(
        message["kind"],
        json!({
            "sendMessage": {
                "text": "offline request",
                "snapshot": observed,
                "expectedRevision": "revision-observed",
                "expectedTurnConfig": observed,
                "attachments": [],
                "mode": "queue"
            }
        })
    );
    assert_eq!(message["updatedAt"], LATER);
    let latest = app.query("latestIntent", json!({ "scope": target }));
    assert_eq!(latest["configuration"], observed);
    assert_eq!(latest["permissionChange"], json!({ "unchanged": {} }));
    assert_eq!(latest["updatedAt"], LATER);
    let prepared = app.ok(prepare_command(target.clone(), "msg-1"), LATER2);
    assert_eq!(prepared["kind"]["sendMessage"]["snapshot"], observed);

    // Cannot verify again after the settings op is completed.
    let (code, _) = app.err(
        resolve(
            target.clone(),
            1,
            json!({ "confirmedAtObserved": { "_0": { "configuration": observed, "revision": "rev" } } }),
        ),
        LATER2,
    );
    assert_eq!(code, "invalidPermissionVerification");

    // Conflict verification mutates settings and cascades to bound messages.
    let conflict_scope = scope("session-conflict-verif");
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": conflict_scope,
                "configuration": intended,
                "permissionChange": { "pendingVerification": {} },
                "operationId": "set-c"
            }),
        ),
        BASE,
    );
    app.ok(
        queue_command(
            conflict_scope.clone(),
            "msg-c",
            "draft-c",
            "offline",
            intended.clone(),
        ),
        SOON,
    );
    let conflict = json!({
        "reason": "PERMISSION_VERIFICATION_CONFLICT",
        "expectedRevision": "revision-local",
        "observedRevision": "revision-observed",
        "observedConfiguration": observed
    });
    let result = app.ok(
        resolve(
            conflict_scope.clone(),
            1,
            json!({ "conflict": { "_0": conflict } }),
        ),
        LATER,
    );
    assert_eq!(result, Value::Null);
    let ops = app.query("operations", json!({ "scope": conflict_scope }));
    let settings = find_operation(&ops, "set-c").unwrap();
    assert_eq!(settings["state"], json!({ "conflict": { "_0": conflict } }));
    assert_eq!(settings["updatedAt"], LATER);
    assert_eq!(
        settings["kind"]["updateSettings"]["configuration"],
        intended
    );
    let message = find_operation(&ops, "msg-c").unwrap();
    assert_eq!(message["state"], json!({ "conflict": { "_0": conflict } }));
    assert_eq!(message["updatedAt"], LATER);
    let latest = app.query("latestIntent", json!({ "scope": conflict_scope }));
    assert_eq!(latest["configuration"], intended);
    assert_eq!(
        latest["permissionChange"],
        json!({ "pendingVerification": {} })
    );
    assert_eq!(latest["updatedAt"], SOON);
}

#[test]
fn permission_action_accept_keep_local_and_guards() {
    let mut app = TestApp::new();
    let intended = config(Some("model-a"), Some("high"), Some("danger-full-access"));
    let observed = config(Some("model-a"), Some("high"), Some("read-only"));

    // acceptObserved on pending verification completes settings, unlocks
    // bound messages and updates intents.
    let target = scope("session-accept");
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": intended,
                "permissionChange": { "pendingVerification": {} },
                "expectedRevision": "revision-old",
                "operationId": "set-a"
            }),
        ),
        BASE,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-a",
            "draft-a",
            "explicit review",
            intended.clone(),
        ),
        SOON,
    );
    let resolved = app.ok(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": target,
                "operationId": "set-a",
                "action": {
                    "acceptObserved": {
                        "_0": {
                            "configuration": observed,
                            "revision": "revision-observed"
                        }
                    }
                }
            }),
        ),
        LATER,
    );
    assert_eq!(resolved["state"], json!({ "completed": {} }));
    assert_eq!(
        resolved["kind"],
        json!({
            "updateSettings": {
                "configuration": observed,
                "expectedRevision": "revision-observed"
            }
        })
    );
    assert_eq!(resolved["updatedAt"], LATER);
    let ops = app.query("operations", json!({ "scope": target }));
    let message = find_operation(&ops, "msg-a").unwrap();
    assert_eq!(message["state"], json!({ "ready": {} }));
    assert_eq!(message["kind"]["sendMessage"]["snapshot"], observed);
    assert_eq!(
        message["kind"]["sendMessage"]["expectedRevision"],
        "revision-observed"
    );
    assert_eq!(
        message["kind"]["sendMessage"]["expectedTurnConfig"],
        observed
    );
    let latest = app.query("latestIntent", json!({ "scope": target }));
    assert_eq!(latest["configuration"], observed);
    assert_eq!(latest["permissionChange"], json!({ "unchanged": {} }));
    assert_eq!(latest["updatedAt"], LATER);
    let prepared = app.ok(prepare_command(target, "msg-a"), LATER2);
    assert_eq!(prepared["submissionCount"], 1);

    // keepLocalAtObservedRevision retries a conflicted settings op at the
    // observed revision and realigns dependent messages.
    let local = config(Some("model-a"), Some("high"), Some("workspace-write"));
    let target = scope("session-retry");
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": local,
                "expectedRevision": "revision-stale",
                "operationId": "set-r"
            }),
        ),
        BASE,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-r",
            "draft-r",
            "conflicting",
            local.clone(),
        ),
        SOON,
    );
    app.ok(prepare_command(target.clone(), "set-r"), SOON);
    app.ok(
        host_result_command(
            target.clone(),
            "set-r",
            json!({
                "conflict": {
                    "_0": {
                        "reason": "SETTINGS_CONFLICT",
                        "expectedRevision": "revision-stale",
                        "observedRevision": "revision-current",
                        "expectedConfiguration": local,
                        "observedConfiguration": local
                    }
                }
            }),
        ),
        SOON,
    );
    let resolved = app.ok(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": target,
                "operationId": "set-r",
                "action": {
                    "keepLocalAtObservedRevision": { "_0": "revision-current" }
                }
            }),
        ),
        LATER,
    );
    assert_eq!(resolved["state"], json!({ "ready": {} }));
    assert_eq!(
        resolved["kind"],
        json!({
            "updateSettings": {
                "configuration": local,
                "expectedRevision": "revision-current"
            }
        })
    );
    let ops = app.query("operations", json!({ "scope": target }));
    let message = find_operation(&ops, "msg-r").unwrap();
    assert_eq!(message["state"], json!({ "ready": {} }));
    assert_eq!(
        message["kind"]["sendMessage"]["expectedRevision"],
        "revision-current"
    );
    assert_eq!(message["kind"]["sendMessage"]["snapshot"], local);
    assert_eq!(message["kind"]["sendMessage"]["expectedTurnConfig"], local);

    // Revision missing leaves the journal untouched.
    let target = scope("session-rev-missing");
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": local,
                "permissionChange": { "pendingVerification": {} },
                "operationId": "set-m"
            }),
        ),
        BASE,
    );
    let before = app.journal_value();
    let (code, _) = app.err(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": target,
                "operationId": "set-m",
                "action": {
                    "acceptObserved": {
                        "_0": { "configuration": observed, "revision": "   " }
                    }
                }
            }),
        ),
        SOON,
    );
    assert_eq!(code, "revisionMissing");
    assert_eq!(app.journal_value(), before);
    let (code, _) = app.err(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": target,
                "operationId": "set-m",
                "action": {
                    "keepLocalAtObservedRevision": { "_0": "  " }
                }
            }),
        ),
        SOON,
    );
    assert_eq!(code, "revisionMissing");
    assert_eq!(app.journal_value(), before);

    // Direct fallback shapes accepted for hand-written action/verification.
    let resolved = app.ok(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": target,
                "operationId": "set-m",
                "action": {
                    "acceptObserved": {
                        "configuration": observed,
                        "revision": "rev-plain"
                    }
                }
            }),
        ),
        SOON,
    );
    assert_eq!(resolved["state"], json!({ "completed": {} }));

    // Message conflict resolves through acceptObserved and keepLocal.
    let msg_scope = scope("session-msg-conflict");
    app.ok(select_command(msg_scope.clone(), "ms", local.clone()), BASE);
    app.ok(
        queue_command(msg_scope.clone(), "mm", "dm", "text", local.clone()),
        SOON,
    );
    app.ok(prepare_command(msg_scope.clone(), "ms"), SOON);
    app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": msg_scope,
                "operationId": "ms",
                "configuration": local,
                "revision": "rev-1"
            }),
        ),
        SOON,
    );
    app.ok(prepare_command(msg_scope.clone(), "mm"), LATER);
    app.ok(
        host_result_command(
            msg_scope.clone(),
            "mm",
            json!({ "conflict": { "_0": { "reason": "conflict" } } }),
        ),
        LATER,
    );
    let resolved = app.ok(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": msg_scope,
                "operationId": "mm",
                "action": {
                    "acceptObserved": {
                        "_0": { "configuration": observed, "revision": "rev-obs" }
                    }
                }
            }),
        ),
        LATER2,
    );
    assert_eq!(resolved["state"], json!({ "ready": {} }));
    assert_eq!(resolved["kind"]["sendMessage"]["snapshot"], observed);
    assert_eq!(
        resolved["kind"]["sendMessage"]["expectedRevision"],
        "rev-obs"
    );
    assert_eq!(
        resolved["kind"]["sendMessage"]["expectedTurnConfig"],
        observed
    );

    // Message action revision missing.
    let before = app.journal_value();
    let (code, _) = app.err(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": msg_scope,
                "operationId": "mm",
                "action": {
                    "acceptObserved": {
                        "_0": { "configuration": observed, "revision": "" }
                    }
                }
            }),
        ),
        LATER2,
    );
    assert_eq!(code, "invalidPermissionVerification");
    assert_eq!(app.journal_value(), before);
}

// Separate test with accurate expectations for action guards.
#[test]
fn permission_action_guard_errors() {
    let mut app = TestApp::new();
    let local = default_config();
    let target = scope("session-1");
    app.ok(select_command(target.clone(), "set-1", local.clone()), BASE);
    let (code, _) = app.err(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": target,
                "operationId": "set-1",
                "action": {
                    "acceptObserved": {
                        "_0": { "configuration": local, "revision": "rev" }
                    }
                }
            }),
        ),
        SOON,
    );
    assert_eq!(code, "invalidPermissionVerification");

    // Wrong scope yields operationNotFound (not scopeMismatch).
    let (code, _) = app.err(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": scope("other"),
                "operationId": "set-1",
                "action": {
                    "acceptObserved": {
                        "_0": { "configuration": local, "revision": "rev" }
                    }
                }
            }),
        ),
        SOON,
    );
    assert_eq!(code, "operationNotFound");
    let (code, _) = app.err(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": scope(""),
                "operationId": "set-1",
                "action": {
                    "acceptObserved": {
                        "_0": { "configuration": local, "revision": "rev" }
                    }
                }
            }),
        ),
        SOON,
    );
    assert_eq!(code, "operationNotFound");

    // Cancel action delegates requireValidScope -> invalidScope.
    let (code, _) = app.err(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": scope(""),
                "operationId": "set-1",
                "action": { "cancel": {} }
            }),
        ),
        SOON,
    );
    assert_eq!(code, "invalidScope");

    // createSession/stopRun kind in conflict state yields invalid verification.
    let stop_scope = scope("session-stop");
    app.ok(
        cmd(
            "requestStop",
            json!({
                "scope": stop_scope,
                "runId": "run-1",
                "operationId": "stop-1"
            }),
        ),
        BASE,
    );
    app.ok(prepare_command(stop_scope.clone(), "stop-1"), SOON);
    app.ok(
        host_result_command(
            stop_scope.clone(),
            "stop-1",
            json!({ "conflict": { "_0": { "reason": "stop conflict" } } }),
        ),
        SOON,
    );
    let (code, _) = app.err(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": stop_scope,
                "operationId": "stop-1",
                "action": {
                    "acceptObserved": {
                        "_0": { "configuration": local.clone(), "revision": "rev" }
                    }
                }
            }),
        ),
        SOON,
    );
    assert_eq!(code, "invalidPermissionVerification");

    // Cancel action on a ready message cancels it and restores its draft.
    let cancel_scope = scope("session-cancel-action");
    let message = app.ok(
        queue_command(
            cancel_scope.clone(),
            "msg-action",
            "draft-action",
            "restore me",
            local.clone(),
        ),
        BASE,
    );
    app.ok(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": cancel_scope,
                "operationId": "msg-action",
                "action": { "cancel": {} }
            }),
        ),
        SOON,
    );
    let op = app_operation(&app, &cancel_scope, "msg-action").unwrap();
    assert_eq!(op["state"], json!({ "canceled": {} }));
    assert_eq!(op["updatedAt"], SOON);
    let draft = app.query("draft", json!({ "scope": cancel_scope }));
    assert_eq!(draft["id"], message["draftID"]);
    assert_eq!(draft["text"], "restore me");
    assert_eq!(draft["updatedAt"], SOON);

    // Cancel action on a submitted message is cannotCancelSubmitted.
    let submitted_scope = scope("session-cancel-action-submitted");
    app.ok(
        queue_command(
            submitted_scope.clone(),
            "msg-sub",
            "draft-sub",
            "sent",
            local.clone(),
        ),
        BASE,
    );
    app.ok(prepare_command(submitted_scope.clone(), "msg-sub"), SOON);
    let (code, _) = app.err(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": submitted_scope,
                "operationId": "msg-sub",
                "action": { "cancel": {} }
            }),
        ),
        LATER,
    );
    assert_eq!(code, "cannotCancelSubmitted");

    // keepLocal on a conflicted message keeps its own snapshot.
    let keep_scope = scope("session-keep-local-msg");
    let snapshot = config(Some("model-a"), Some("high"), Some("workspace-write"));
    app.ok(
        select_command(keep_scope.clone(), "ks", snapshot.clone()),
        BASE,
    );
    app.ok(
        queue_command(keep_scope.clone(), "km", "dk", "msg", snapshot.clone()),
        SOON,
    );
    app.ok(prepare_command(keep_scope.clone(), "ks"), SOON);
    app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": keep_scope,
                "operationId": "ks",
                "configuration": snapshot,
                "revision": "rev-1"
            }),
        ),
        SOON,
    );
    app.ok(prepare_command(keep_scope.clone(), "km"), LATER);
    app.ok(
        host_result_command(
            keep_scope.clone(),
            "km",
            json!({ "conflict": { "_0": { "reason": "conflict" } } }),
        ),
        LATER,
    );
    let resolved = app.ok(
        cmd(
            "resolvePermissionAction",
            json!({
                "scope": keep_scope,
                "operationId": "km",
                "action": {
                    "keepLocalAtObservedRevision": { "_0": "rev-observed" }
                }
            }),
        ),
        LATER2,
    );
    assert_eq!(resolved["kind"]["sendMessage"]["snapshot"], snapshot);
    assert_eq!(
        resolved["kind"]["sendMessage"]["expectedRevision"],
        "rev-observed"
    );
    assert_eq!(resolved["state"], json!({ "ready": {} }));
}

// ---------------------------------------------------------------------------
// cancel / requestStop
// ---------------------------------------------------------------------------

#[test]
fn cancel_restores_drafts_pauses_dependents_and_guards() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let authority = default_config();

    // Cancel settings while two messages depend on it -> dependents paused.
    app.ok(
        select_command(target.clone(), "set-1", authority.clone()),
        BASE,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-1",
            "draft-a",
            "old prompt",
            authority.clone(),
        ),
        SOON,
    );
    app.ok(
        queue_command(
            target.clone(),
            "msg-2",
            "draft-a",
            "newer prompt",
            authority.clone(),
        ),
        LATER,
    );
    let canceled = app.ok(cancel_command(target.clone(), "set-1"), LATER2);
    assert_eq!(canceled["id"], "set-1");
    assert_eq!(canceled["state"], json!({ "canceled": {} }));
    assert_eq!(canceled["updatedAt"], LATER2);
    let ops = app.query("operations", json!({ "scope": target }));
    for id in ["msg-1", "msg-2"] {
        let op = find_operation(&ops, id).unwrap();
        assert_eq!(
            op["state"],
            json!({
                "paused": {
                    "_0": { "dependencyCanceled": { "_0": "set-1" } }
                }
            })
        );
        assert_eq!(op["updatedAt"], LATER2);
    }
    // Draft text is still the latest queued text; canceling the settings op
    // does not rewrite drafts.
    let draft = app.query("draft", json!({ "scope": target }));
    assert_eq!(draft["text"], "newer prompt");

    // Cancel paused/completed message restores its exact text into the existing
    // draft, preserving draft identity and createdAt.
    let canceled_msg = app.ok(cancel_command(target.clone(), "msg-1"), AFTER_24H);
    assert_eq!(canceled_msg["state"], json!({ "canceled": {} }));
    assert_eq!(canceled_msg["updatedAt"], AFTER_24H);
    let draft = app.query("draft", json!({ "scope": target }));
    assert_eq!(draft["id"], "draft-a");
    assert_eq!(draft["text"], "old prompt");
    assert_eq!(draft["createdAt"], SOON);
    assert_eq!(draft["updatedAt"], AFTER_24H);

    // Canceling already canceled is terminalOperation.
    let (code, _) = app.err(cancel_command(target.clone(), "msg-1"), AFTER_24H);
    assert_eq!(code, "terminalOperation");

    // Submitted states refuse cancellation.
    let submit_scope = scope("session-submit-cancel");
    app.ok(
        queue_command(
            submit_scope.clone(),
            "msg-s",
            "draft-s",
            "sent",
            authority.clone(),
        ),
        BASE,
    );
    app.ok(prepare_command(submit_scope.clone(), "msg-s"), SOON);
    for result in [json!({ "responseLost": {} }), json!({ "accepted": {} })] {
        let (code, _) = app.err(cancel_command(submit_scope.clone(), "msg-s"), SOON);
        if code != "cannotCancelSubmitted" && code != "terminalOperation" {
            panic!("unexpected cancel error {code}");
        }
        // advance state; once in awaitingQuery, cancel still refuses.
        let _ = app.ok(
            host_result_command(submit_scope.clone(), "msg-s", result),
            SOON,
        );
        let (code, _) = app.err(cancel_command(submit_scope.clone(), "msg-s"), SOON);
        assert_eq!(code, "cannotCancelSubmitted");
    }
    app.ok(
        host_result_command(submit_scope.clone(), "msg-s", json!({ "executing": {} })),
        SOON,
    );
    let (code, _) = app.err(cancel_command(submit_scope.clone(), "msg-s"), SOON);
    assert_eq!(code, "cannotCancelSubmitted");
    app.ok(
        host_result_command(submit_scope.clone(), "msg-s", json!({ "completed": {} })),
        SOON,
    );
    let (code, _) = app.err(cancel_command(submit_scope.clone(), "msg-s"), SOON);
    assert_eq!(code, "terminalOperation");

    // Rejected and awaitingConfirmation messages can be canceled and restore
    // their draft.
    let rejected_scope = scope("session-rejected-cancel");
    app.ok(
        queue_command(
            rejected_scope.clone(),
            "rm",
            "draft-r",
            "rejected text",
            authority.clone(),
        ),
        BASE,
    );
    app.ok(prepare_command(rejected_scope.clone(), "rm"), SOON);
    app.ok(
        host_result_command(
            rejected_scope.clone(),
            "rm",
            json!({ "rejected": { "reason": "no" } }),
        ),
        SOON,
    );
    let canceled = app.ok(cancel_command(rejected_scope.clone(), "rm"), LATER);
    assert_eq!(canceled["state"], json!({ "canceled": {} }));
    let draft = app.query("draft", json!({ "scope": rejected_scope }));
    assert_eq!(draft["text"], "rejected text");

    let stale_scope = scope("session-stale-cancel");
    app.ok(
        queue_command(
            stale_scope.clone(),
            "sm",
            "draft-st",
            "stale text",
            authority.clone(),
        ),
        BASE,
    );
    app.ok(bare("recoverUnsubmitted"), AFTER_24H);
    let canceled = app.ok(cancel_command(stale_scope.clone(), "sm"), AFTER_24H);
    assert_eq!(canceled["state"], json!({ "canceled": {} }));
    let draft = app.query("draft", json!({ "scope": stale_scope }));
    assert_eq!(draft["text"], "stale text");

    // Cancel create session pauses its dependent settings operation.
    let draft = begin_default(&mut app, "draft-dep");
    let draft_scope = draft["scope"].clone();
    let canceled_create = app.ok(
        cancel_command(draft_scope.clone(), "draft-dep-create"),
        LATER,
    );
    assert_eq!(canceled_create["state"], json!({ "canceled": {} }));
    let settings = app_operation(&app, &draft_scope, "draft-dep-settings").unwrap();
    assert_eq!(
        settings["state"],
        json!({
            "paused": {
                "_0": { "dependencyCanceled": { "_0": "draft-dep-create" } }
            }
        })
    );
    // Draft text/id unchanged by canceling a create operation.
    let draft_after = app.query("draft", json!({ "scope": draft_scope }));
    assert_eq!(draft_after["id"], "draft-dep");
    assert_eq!(draft_after["text"], "first prompt");
    assert_eq!(draft_after["createdAt"], BASE);
    assert_eq!(draft_after["updatedAt"], BASE);

    // Draft scope message cancellation preserves workspace and create op.
    let draft2 = begin_default(&mut app, "draft-msg");
    let draft2_scope = draft2["scope"].clone();
    app.ok(
        queue_command(
            draft2_scope.clone(),
            "draft-msg-op",
            "ignored",
            "draft scope text",
            authority,
        ),
        SOON,
    );
    let canceled = app.ok(cancel_command(draft2_scope.clone(), "draft-msg-op"), LATER);
    assert_eq!(canceled["state"], json!({ "canceled": {} }));
    let draft_after = app.query("draft", json!({ "scope": draft2_scope }));
    assert_eq!(draft_after["id"], "draft-msg");
    assert_eq!(draft_after["text"], "draft scope text");
    assert_eq!(draft_after["workspacePath"], "/workspace");
    assert_eq!(draft_after["createOperationID"], "draft-msg-create");
    assert_eq!(draft_after["createdAt"], BASE);
    assert_eq!(draft_after["updatedAt"], LATER);

    // Scope/id errors.
    let (code, _) = app.err(cancel_command(scope(""), "set-1"), LATER);
    assert_eq!(code, "invalidScope");
    let (code, _) = app.err(cancel_command(target.clone(), "missing"), LATER);
    assert_eq!(code, "operationNotFound");
    let (code, _) = app.err(cancel_command(scope("other"), "set-1"), LATER);
    assert_eq!(code, "scopeMismatch");
}

#[test]
fn cancel_without_existing_draft_uses_deterministic_fallback_id() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let authority = default_config();
    app.ok(
        queue_command(
            target.clone(),
            "msg-1",
            "draft-a",
            "restore exact",
            authority,
        ),
        BASE,
    );
    // Remove drafts to simulate a journal with no compose slot for the scope.
    let mut journal = app.journal_value();
    journal["drafts"] = json!([]);
    let text = serde_json::to_string(&journal).unwrap();
    let mut app = TestApp::from_journal(&text);
    let canceled = app.ok(cancel_command(target.clone(), "msg-1"), SOON);
    assert_eq!(canceled["state"], json!({ "canceled": {} }));
    let draft = app.query("draft", json!({ "scope": target }));
    assert_eq!(draft["id"], "cancel-msg-1");
    assert_eq!(draft["text"], "restore exact");
    assert_eq!(draft["createdAt"], SOON);
    assert_eq!(draft["updatedAt"], SOON);
    assert!(draft.get("workspacePath").is_none());
    assert!(draft.get("createOperationID").is_none());
}

#[test]
fn request_stop_and_scope_validations() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let stop = cmd(
        "requestStop",
        json!({
            "scope": target,
            "runId": "run-1",
            "operationId": "stop-1"
        }),
    );
    let created = app.ok(stop.clone(), BASE);
    assert_eq!(created["id"], "stop-1");
    assert_eq!(created["scope"], target);
    assert_eq!(created["kind"], json!({ "stopRun": { "runId": "run-1" } }));
    assert_eq!(created["dependsOn"], json!([]));
    assert_eq!(created["createdAt"], BASE);
    assert_eq!(created["updatedAt"], BASE);
    assert_eq!(created["submissionCount"], 0);
    assert_eq!(created["state"], json!({ "ready": {} }));
    assert!(created.get("confirmedAt").is_none());
    let op = app_operation(&app, &target, "stop-1").unwrap();
    assert_eq!(op, created);

    let (code, _) = app.err(stop, SOON);
    assert_eq!(code, "duplicateIdentity");

    let (code, _) = app.err(
        cmd(
            "requestStop",
            json!({
                "scope": scope("draft-123"),
                "runId": "run-1",
                "operationId": "stop-2"
            }),
        ),
        BASE,
    );
    assert_eq!(code, "operationNotReady");

    let (code, _) = app.err(
        cmd(
            "requestStop",
            json!({
                "scope": scope("  "),
                "runId": "run-1",
                "operationId": "stop-3"
            }),
        ),
        BASE,
    );
    assert_eq!(code, "invalidScope");

    // Queries with an invalid scope simply return empty results.
    assert_eq!(
        app.query("draft", json!({ "scope": scope("") })),
        Value::Null
    );
    assert_eq!(
        app.query("latestIntent", json!({ "scope": scope("  ") })),
        Value::Null
    );
    assert_eq!(
        app.query("operations", json!({ "scope": scope("") })),
        json!([])
    );

    // Mutations reject invalid scopes.
    let invalid_scope = scope(" \t\n");
    let (code, _) = app.err(
        select_command(invalid_scope.clone(), "s", default_config()),
        BASE,
    );
    assert_eq!(code, "invalidScope");
    let (code, _) = app.err(
        queue_command(invalid_scope.clone(), "m", "d", "x", default_config()),
        BASE,
    );
    assert_eq!(code, "invalidScope");
    let (code, _) = app.err(prepare_command(invalid_scope.clone(), "stop-1"), BASE);
    assert_eq!(code, "invalidScope");
    let (code, _) = app.err(cancel_command(invalid_scope.clone(), "stop-1"), BASE);
    assert_eq!(code, "invalidScope");
}

// ---------------------------------------------------------------------------
// JSON shapes and persistence
// ---------------------------------------------------------------------------

#[test]
fn json_shapes_match_swift_codable() {
    let mut app = TestApp::new();
    let draft = begin_default(&mut app, "draft-1");
    let journal = app.journal_value();
    assert_eq!(
        journal["drafts"][0],
        json!({
            "id": "draft-1",
            "scope": {
                "agent": {
                    "serverMode": "local",
                    "canonicalOrigin": "http://127.0.0.1:1",
                    "hostId": "iphone-1",
                    "agentId": "agent-1"
                },
                "sessionId": "draft-draft-1"
            },
            "text": "first prompt",
            "workspacePath": "/workspace",
            "createOperationID": "draft-1-create",
            "createdAt": BASE,
            "updatedAt": BASE
        })
    );
    assert_eq!(journal["drafts"][0], draft);
    assert_eq!(
        journal["intents"][0]["permissionChange"],
        json!({ "unchanged": {} })
    );
    assert_eq!(
        journal["operations"][0]["kind"],
        json!({ "createSession": {} })
    );
    assert_eq!(journal["operations"][0]["state"], json!({ "ready": {} }));
    assert_eq!(
        journal["operations"][1]["kind"],
        json!({
            "updateSettings": {
                "configuration": default_config(),
                "expectedRevision": "revision-0"
            }
        })
    );

    // Rejected uses the labeled reason key (verified against Swift's encoder).
    let target = scope("session-1");
    app.ok(
        queue_command(target.clone(), "msg-r", "draft-r", "x", default_config()),
        BASE,
    );
    app.ok(prepare_command(target.clone(), "msg-r"), SOON);
    app.ok(
        host_result_command(
            target.clone(),
            "msg-r",
            json!({ "rejected": { "reason": "why" } }),
        ),
        SOON,
    );
    let op = app_operation(&app, &target, "msg-r").unwrap();
    assert_eq!(op["state"], json!({ "rejected": { "reason": "why" } }));

    // Conflict empty optionals are omitted; conflict payload uses _0.
    app.ok(
        queue_command(target.clone(), "msg-c", "draft-r", "x", default_config()),
        BASE,
    );
    app.ok(prepare_command(target.clone(), "msg-c"), SOON);
    app.ok(
        host_result_command(
            target.clone(),
            "msg-c",
            json!({ "conflict": { "_0": { "reason": "c" } } }),
        ),
        SOON,
    );
    let op = app_operation(&app, &target, "msg-c").unwrap();
    assert_eq!(
        op["state"],
        json!({ "conflict": { "_0": { "reason": "c" } } })
    );

    // Queue result shape.
    let message = app.ok(
        cmd(
            "queueMessage",
            json!({
                "scope": target,
                "text": "shape",
                "expectedRevision": "rev",
                "expectedTurnConfig": default_config(),
                "operationId": "msg-shape",
                "draftId": "draft-r"
            }),
        ),
        SOON,
    );
    let keys: Vec<&str> = message
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec![
            "attachments",
            "dependsOn",
            "draftID",
            "mode",
            "operationID",
            "scope",
            "snapshot"
        ]
    );
    assert_eq!(message["mode"], "queue");

    // Upload state shapes.
    let att_scope = scope("session-att-shape");
    app.ok(
        cmd(
            "queueMessage",
            json!({
                "scope": att_scope,
                "text": "",
                "expectedRevision": "rev",
                "expectedTurnConfig": default_config(),
                "attachments": [
                    attachment("p", "image", json!({ "pending": {} })),
                    attachment("u", "file", json!({ "uploading": {} })),
                    attachment("d", "image", json!({
                        "uploaded": { "attachmentId": "host", "byteSize": 42 }
                    })),
                    attachment("f", "file", json!({ "failed": { "code": "E" } }))
                ],
                "operationId": "msg-att-shape",
                "draftId": "draft-att-shape"
            }),
        ),
        BASE,
    );
    let op = app_operation(&app, &att_scope, "msg-att-shape").unwrap();
    let attachments = op["kind"]["sendMessage"]["attachments"].as_array().unwrap();
    assert_eq!(attachments[0]["upload"], json!({ "pending": {} }));
    assert_eq!(attachments[1]["upload"], json!({ "uploading": {} }));
    assert_eq!(
        attachments[2]["upload"],
        json!({ "uploaded": { "attachmentId": "host", "byteSize": 42 } })
    );
    assert_eq!(
        attachments[3]["upload"],
        json!({ "failed": { "code": "E" } })
    );

    // Pause downgrade omits nil optionals.
    let none = config(Some("model-a"), Some("high"), None);
    let low = scope("session-shape-none");
    let preset = config(Some("model-a"), Some("high"), Some("read-only"));
    app.ok(select_command(low.clone(), "s1", preset.clone()), BASE);
    app.ok(queue_command(low.clone(), "m1", "d1", "x", preset), SOON);
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": low,
                "configuration": none,
                "permissionChange": { "knownDowngrade": {} },
                "operationId": "s2"
            }),
        ),
        LATER,
    );
    let op = app_operation(&app, &low, "m1").unwrap();
    assert_eq!(
        op["state"],
        json!({
            "paused": {
                "_0": {
                    "permissionDowngraded": {
                        "expected": "read-only"
                    }
                }
            }
        })
    );
}

#[test]
fn persistence_round_trip_and_equivalence() {
    let mut app = TestApp::new();
    let draft = begin_default(&mut app, "draft-1");
    let draft_scope = draft["scope"].clone();
    let selected = default_config();
    app.ok(
        select_command(scope("session-1"), "set-1", selected.clone()),
        BASE,
    );
    app.ok(
        queue_command(
            scope("session-1"),
            "msg-1",
            "draft-a",
            "queued",
            selected.clone(),
        ),
        SOON,
    );
    app.ok(
        cmd(
            "queueMessage",
            json!({
                "scope": draft_scope,
                "text": "",
                "expectedRevision": "rev",
                "expectedTurnConfig": selected,
                "attachments": [attachment("a1", "image", json!({
                    "uploaded": { "attachmentId": "h1", "byteSize": 10 }
                }))],
                "operationId": "msg-att",
                "draftId": "draft-att"
            }),
        ),
        LATER,
    );
    app.ok(
        cmd(
            "requestStop",
            json!({ "scope": scope("session-1"), "runId": "run", "operationId": "stop-1" }),
        ),
        LATER,
    );

    let restored_text = restore_json(Some(&app.journal)).expect("valid");
    let restored_value: Value = serde_json::from_str(&restored_text).unwrap();
    assert_eq!(restored_value, app.journal_value());
    assert_eq!(restore_json(Some(&restored_text)).unwrap(), restored_text);

    let reopened = TestApp::from_journal(&app.journal);
    assert_eq!(
        reopened.query("latestIntent", json!({ "scope": scope("session-1") })),
        app.query("latestIntent", json!({ "scope": scope("session-1") }))
    );
    assert_eq!(
        reopened.query("draft", json!({ "scope": scope("session-1") })),
        app.query("draft", json!({ "scope": scope("session-1") }))
    );
    assert_eq!(
        reopened.query("drafts", json!({})),
        app.query("drafts", json!({}))
    );
    assert_eq!(
        reopened.query("operations", json!({ "scope": scope("session-1") })),
        app.query("operations", json!({ "scope": scope("session-1") }))
    );

    let command = prepare_command(scope("session-1"), "msg-1");
    let original_env = apply_raw(&app.journal, &command, LATER2);
    let reopened_env = apply_raw(&reopened.journal, &command, LATER2);
    assert_eq!(original_env, reopened_env);
}

#[test]
fn apply_error_journal_round_trips_after_mutation() {
    let mut app = TestApp::new();
    let target = scope("session-1");
    let selected = default_config();
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": selected,
                "expectedRevision": "old",
                "operationId": "set-1"
            }),
        ),
        BASE,
    );
    app.ok(
        queue_command(target.clone(), "msg-1", "draft-a", "x", selected.clone()),
        SOON,
    );
    app.ok(prepare_command(target.clone(), "set-1"), SOON);
    app.ok(
        cmd(
            "recordSettingsCompletion",
            json!({
                "scope": target,
                "operationId": "set-1",
                "configuration": selected,
                "revision": "rev"
            }),
        ),
        SOON,
    );
    // Queue another stale message and mutate it through confirmation error.
    app.ok(
        queue_command(target.clone(), "msg-stale", "draft-a", "stale", selected),
        BASE,
    );
    let envelope = app.raw(prepare_command(target.clone(), "msg-stale"), AFTER_24H);
    assert_eq!(envelope["error"], "confirmationRequired");
    let restored = restore_json_from_envelope(&envelope);
    assert_eq!(restored, envelope["journal"]);
    let op = journal_operation(&restored, "msg-stale");
    assert_eq!(
        op["state"],
        json!({ "awaitingConfirmation": { "_0": { "unsubmittedLongerThan24Hours": {} } } })
    );
    assert_eq!(op["updatedAt"], AFTER_24H);
}

#[test]
fn date_conversion_handles_epoch_offsets_and_leap_years() {
    // Pending verification observed settings with offset dates in stored
    // journal normalize to UTC.
    let mut app = TestApp::new();
    let target = scope("session-1");
    app.ok(
        cmd(
            "recordSelection",
            json!({
                "scope": target,
                "configuration": default_config(),
                "permissionChange": { "pendingVerification": {} },
                "operationId": "set-1"
            }),
        ),
        "2024-02-29T23:59:59-02:00",
    );
    let journal = app.journal_value();
    assert_eq!(
        journal["operations"][0]["createdAt"],
        "2024-03-01T01:59:59Z"
    );
    let restored = restore_json(Some(&serde_json::to_string(&journal).unwrap())).unwrap();
    let restored_value: Value = serde_json::from_str(&restored).unwrap();
    assert_eq!(
        restored_value["operations"][0]["createdAt"],
        "2024-03-01T01:59:59Z"
    );
}

#[test]
fn bad_command_fields_are_rejected() {
    let valid = restore_json(None).unwrap();
    let bad_commands = [
        json!({"type": 1}),
        json!({"type": "latestIntent"}),
        json!({"type": "latestIntent", "scope": {"agent": {}, "sessionId": "s"}}),
        json!({"type": "latestIntent", "scope": {"agent": {
            "serverMode": "bogus",
            "canonicalOrigin": "x",
            "hostId": "h",
            "agentId": "a"
        }, "sessionId": "s"}}),
        json!({"type": "beginDraft", "agent": agent("h"), "text": "x", "configuration": {},
               "draftId": "", "createOperationId": "c", "settingsOperationId": "s"}),
        json!({"type": "queueMessage", "scope": scope("s"), "text": "x",
               "expectedRevision": "r", "expectedTurnConfig": {}, "operationId": "o",
               "draftId": "d", "mode": "bogus"}),
        json!({"type": "queueMessage", "scope": scope("s"), "text": "x",
               "expectedRevision": "r", "expectedTurnConfig": {}, "operationId": "",
               "draftId": "d"}),
        json!({"type": "recordSelection", "scope": scope("s"), "configuration": {},
               "permissionChange": {"bogus": {}}, "operationId": "o"}),
        json!({"type": "recordHostResult", "scope": scope("s"), "operationId": "o",
               "result": {"bogus": {}}}),
        json!({"type": "recordHostResult", "scope": scope("s"), "operationId": "o",
               "result": {"rejected": {"_0": "wrong"}}}),
        json!({"type": "resolvePermissionVerification", "scope": scope("s"),
               "generation": 1, "verification": {"bogus": {}}}),
        json!({"type": "resolvePermissionAction", "scope": scope("s"),
               "operationId": "o", "action": {"bogus": {}}}),
        json!({"type": "requestStop", "scope": scope("s"), "runId": "r",
               "operationId": ""}),
        json!({"type": "prepareSubmission", "scope": scope("s")}),
    ];
    let valid_value: Value = serde_json::from_str(&valid).unwrap();
    for command in bad_commands {
        let envelope = apply_raw(&valid, &command, BASE);
        assert_eq!(envelope["error"], "badCommand", "command: {command}");
        assert_eq!(envelope["journal"], valid_value);
        assert_eq!(envelope["result"], Value::Null);
    }
}
