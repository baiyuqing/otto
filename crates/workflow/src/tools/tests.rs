use super::*;
use crate::driver::{Clock, SystemClock};
use crate::sqlite::SqliteStore;

const FLOW: &str = "apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: gated }
spec:
  entrypoint: main
  templates:
  - name: main
    steps: [[{ name: approve, template: gate }]]
  - name: gate
    suspend: { prompt: Ship it? }
";

fn context(workspace: &str) -> Context {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    Context {
        service: Some(Arc::new(Service {
            store: Arc::new(SqliteStore::open_in_memory().unwrap()),
            clock,
            workspace: workspace.into(),
            owner: "test".into(),
        })),
        workspace: workspace.into(),
        wake: Arc::new(Notify::new()),
    }
}

fn raw(value: serde_json::Value) -> Box<RawValue> {
    RawValue::from_string(value.to_string()).unwrap()
}

async fn call(tool: &dyn Tool, value: serde_json::Value) -> ToolResult {
    tool.execute(&raw(value), &CancellationToken::new()).await
}

#[tokio::test]
async fn submit_list_get_decide_and_stop_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path().to_str().unwrap());
    let tools = tools(&context);
    let names: Vec<String> = tools.iter().map(|t| t.definition().name).collect();
    assert_eq!(
        names,
        [
            "workflow_submit",
            "workflow_list",
            "workflow_get",
            "workflow_decide",
            "workflow_stop"
        ]
    );

    let submitted = call(
        tools[0].as_ref(),
        json!({"yaml": FLOW, "idempotency_key": "k1"}),
    )
    .await;
    assert!(!submitted.is_error, "{}", submitted.content);
    let id = submitted
        .content
        .lines()
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
        .to_string();

    let again = call(
        tools[0].as_ref(),
        json!({"yaml": FLOW, "idempotency_key": "k1"}),
    )
    .await;
    assert!(
        again.content.starts_with("Already submitted"),
        "{}",
        again.content
    );

    let listed = call(tools[1].as_ref(), json!({})).await;
    assert!(listed.content.contains(&id));

    let missing = call(tools[2].as_ref(), json!({"run_id": "nope"})).await;
    assert!(missing.is_error);

    // The gate does not exist until the run is driven: a decision conflicts.
    let early = call(
        tools[3].as_ref(),
        json!({"run_id": id, "step": "main.approve", "decision": "approve"}),
    )
    .await;
    assert!(early.is_error);

    let stopped = call(tools[4].as_ref(), json!({"run_id": id})).await;
    assert!(
        stopped.content.contains("status=stopping"),
        "{}",
        stopped.content
    );
    let repeat = call(tools[4].as_ref(), json!({"run_id": id})).await;
    assert!(!repeat.is_error, "a repeated stop is a no-op");
}

#[tokio::test]
async fn submit_validates_before_storing_and_asks_for_consent() {
    let dir = tempfile::tempdir().unwrap();
    let context = context(dir.path().to_str().unwrap());
    let submit = SubmitTool(context.clone());
    let bad = call(
        &submit,
        json!({"yaml": FLOW.replace("template: gate", "template: nope")}),
    )
    .await;
    assert!(bad.is_error);
    assert!(bad.content.contains("invalid workflow"), "{}", bad.content);
    assert!(
        context
            .service
            .as_ref()
            .unwrap()
            .list(10)
            .unwrap()
            .is_empty()
    );

    let both = call(&submit, json!({"yaml": FLOW, "name": "x"})).await;
    assert!(both.is_error);

    let spec = submit
        .approval_spec(&raw(json!({"yaml": FLOW})))
        .unwrap()
        .unwrap();
    assert!(spec.details.contains("approval gate"), "{}", spec.details);
}

#[tokio::test]
async fn tools_report_a_missing_store() {
    let mut context = context("/ws");
    context.service = None;
    let list = ListTool(context);
    let result = call(&list, json!({})).await;
    assert!(result.is_error);
    assert!(result.content.contains("workflow-runs.db"));
}

#[test]
#[ignore = "prints the tool schemas for the controller's golden file"]
fn print_definitions() {
    let context = context("/ws");
    for tool in tools(&context) {
        println!(
            "SCHEMA {}",
            serde_json::to_string(&tool.definition()).unwrap()
        );
    }
}
