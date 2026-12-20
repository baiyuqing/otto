//! The `update_plan` definition the model receives, checked against the
//! limits the session manual documents (up to 20 steps, each one line of at
//! most 200 characters, status `pending`, `in_progress` or `completed`) and
//! against what `execute` accepts.

use super::*;
use otto_transcript::MemorySession;

#[tokio::test]
async fn definition_publishes_the_update_plan_name_and_a_schema_execute_accepts() {
    let session = Arc::new(MemorySession::new());
    let tool = UpdatePlan::new(session.clone(), &[]);
    let definition = tool.definition();
    assert_eq!(definition.name, "update_plan");
    assert!(
        definition
            .description
            .contains("Each call replaces the user-visible session checklist."),
        "{}",
        definition.description
    );
    let schema: serde_json::Value =
        serde_json::from_str(definition.parameters.as_ref().unwrap().get()).unwrap();
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["required"], json!(["steps"]));
    let steps = &schema["properties"]["steps"];
    assert_eq!(steps["type"], "array");
    assert_eq!(steps["maxItems"], 20);
    let item = &steps["items"];
    assert_eq!(item["additionalProperties"], false);
    assert_eq!(item["required"], json!(["text", "status"]));
    assert_eq!(item["properties"]["text"]["minLength"], 1);
    assert_eq!(item["properties"]["text"]["maxLength"], 200);
    let statuses = json!(["pending", "in_progress", "completed"]);
    assert_eq!(item["properties"]["status"]["enum"], statuses);

    // A plan at the schema's step and length limits that uses every listed
    // status is accepted and stored whole.
    let plan: Vec<_> = (0..20)
        .map(|n| {
            let status = statuses[n.min(2)].clone();
            json!({"text": format!("{n:0>200}"), "status": status})
        })
        .collect();
    let raw = RawValue::from_string(json!({ "steps": plan }).to_string()).unwrap();
    let result = tool.execute(&raw, &CancellationToken::new()).await;
    assert!(!result.is_error, "{}", result.content);
    assert_eq!(session.plan().len(), 20);
}
