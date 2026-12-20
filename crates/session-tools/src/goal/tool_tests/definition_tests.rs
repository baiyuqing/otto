//! The `manage_goal` definition the model receives: the name, the evidence
//! reference forms the description names, and an input schema whose
//! properties are the arguments `execute` accepts.

use super::*;

/// The decoded input schema of `definition`.
fn schema(definition: &ToolDefinition) -> serde_json::Value {
    serde_json::from_str(definition.parameters.as_ref().unwrap().get()).unwrap()
}

#[test]
fn definition_publishes_the_manage_goal_name_evidence_forms_and_input_schema() {
    let definition = Fixture::new().tool.definition();
    assert_eq!(definition.name, "manage_goal");
    for form in ["operation:<successful tool-call ID>", "user:<message ID>"] {
        assert!(definition.description.contains(form), "{form}");
    }
    let schema = schema(&definition);
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["required"], json!(["action"]));
    let properties = &schema["properties"];
    assert_eq!(
        properties["action"]["enum"],
        json!([
            "draft",
            "activate",
            "achieved",
            "blocked",
            "retry_exhausted",
            "awaiting_user",
            "failed",
            "retry",
            "pause",
            "cancel",
            "resume"
        ])
    );
    assert_eq!(properties["revision"]["minimum"], 1);
    assert_eq!(
        properties["max_retries"],
        json!({"type": "integer", "minimum": 0, "maximum": 10})
    );
    for list in ["criteria", "evidence"] {
        assert_eq!(
            properties[list],
            json!({"type": "array", "items": {"type": "string"}}),
            "{list}"
        );
    }
}

#[tokio::test]
async fn every_schema_property_is_an_accepted_argument_and_others_are_refused() {
    let fixture = Fixture::new();
    fixture.user_says("Set a persistent goal").await;
    let schema = schema(&fixture.tool.definition());
    let mut names: Vec<&str> = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "action",
            "criteria",
            "evidence",
            "max_retries",
            "note",
            "objective",
            "revision",
            "user_message_id",
            "user_quote"
        ]
    );
    let all = json!({
        "action": "draft",
        "objective": "Fix duplicate exports",
        "criteria": ["Export tests pass"],
        "note": "",
        "evidence": [],
        "user_message_id": USER_ID,
        "user_quote": "persistent goal",
        "max_retries": 1
    });
    // `revision` is left out because a first draft has none.
    assert_updated(&fixture.call(all).await, &fixture.session);
    let unknown = fixture
        .call(json!({"action": "pause", "revision": 1, "reason": "x"}))
        .await;
    assert!(unknown.is_error);
    assert!(
        unknown.content.contains("unknown field"),
        "{}",
        unknown.content
    );
}
