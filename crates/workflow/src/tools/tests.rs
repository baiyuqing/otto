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

const TOOL_FLOW: &str = "apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: create }
spec:
  entrypoint: main
  templates:
  - name: main
    steps: [[{ name: call, template: work }]]
  - name: work
    tool: { name: mcp__api__create, arguments: {} }
";

/// Submits `yaml` and advances the run once, as the driver would.
fn submit_and_advance(context: &Context, yaml: &str) -> Run {
    let service = context.service.clone().unwrap();
    let bundle = crate::catalog::load_text(&context.workspace, yaml).unwrap();
    let run = service
        .submit(Submit {
            bundle,
            parameters: Default::default(),
            idempotency_key: String::new(),
        })
        .unwrap()
        .run()
        .clone();
    service
        .store
        .update(&run.id, None, 0, &mut |run| {
            crate::engine::advance(&mut run.state, &run.bundle, 0);
            Ok(true)
        })
        .unwrap()
}

#[tokio::test]
async fn submit_by_name_loads_the_definition_file() {
    let dir = tempfile::tempdir().unwrap();
    let definitions = dir.path().join(crate::catalog::DIRECTORY);
    std::fs::create_dir_all(&definitions).unwrap();
    std::fs::write(definitions.join("gated.yaml"), FLOW).unwrap();
    let context = context(dir.path().to_str().unwrap());
    let result = call(&SubmitTool(context.clone()), json!({"name": "gated"})).await;
    assert!(!result.is_error, "{}", result.content);
    let runs = context.service.as_ref().unwrap().list(10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].name, "gated");
    assert_eq!(
        result.content,
        format!("Submitted.\n{} gated status=running revision=1", runs[0].id)
    );
}

#[tokio::test]
async fn listing_an_empty_workspace_says_so() {
    let context = context("/ws");
    let result = call(&ListTool(context), json!({})).await;
    assert!(!result.is_error);
    assert_eq!(result.content, "No workflow runs in this workspace.");
}

#[test]
fn parse_decision_accepts_exactly_the_five_decision_words() {
    assert_eq!(parse_decision("approve"), Some(Decision::Approve));
    assert_eq!(parse_decision("reject"), Some(Decision::Reject));
    assert_eq!(parse_decision("retry"), Some(Decision::Retry));
    assert_eq!(parse_decision("skip"), Some(Decision::Skip));
    assert_eq!(parse_decision("fail"), Some(Decision::Fail));
    assert_eq!(parse_decision("Approve"), None);
    assert_eq!(parse_decision(""), None);
}

#[test]
fn a_decision_always_asks_the_user_with_the_run_step_and_decision() {
    let decide = DecideTool(context("/ws"));
    let spec = decide
        .approval_spec(&raw(
            json!({"run_id": "r1", "step": "main.approve", "decision": "approve"}),
        ))
        .unwrap()
        .expect("a decision needs consent");
    let details = "run r1 step main.approve: approve";
    assert_eq!(spec.details, details);
    assert_eq!(spec.version, otto_approval::digest(details));
    assert_eq!(spec.source, "workflow");
    assert_eq!(spec.authority, otto_core::approval::Authority::Consent);
    assert_eq!(spec.title, "approve workflow step main.approve?");
    assert_eq!(spec.reason, "Workflow decisions are made by a person.");
    assert!(!spec.persistent);
}

#[test]
fn format_run_lists_the_gate_of_a_waiting_run() {
    let context = context("/ws");
    let run = submit_and_advance(&context, FLOW);
    assert_eq!(run.state.phase, RunPhase::Waiting);
    assert_eq!(
        format_run(&run, false),
        format!(
            "{} gated status=waiting revision=2\n  needs decision: main.approve (Waiting) Ship it?",
            run.id
        )
    );
    assert_eq!(
        format_run(&run, true),
        format!(
            "{} gated status=waiting revision=2\n  needs decision: main.approve (Waiting) Ship it?\
             \n  main Steps Pending attempts=0\
             \n  main.approve Suspend Waiting attempts=0 message=\"Ship it?\"",
            run.id
        )
    );
}

#[test]
fn format_run_lists_the_interrupted_step_of_a_paused_run() {
    let context = context("/ws");
    let mut run = submit_and_advance(&context, TOOL_FLOW);
    crate::engine::apply(
        &mut run.state,
        &run.bundle,
        "main.call",
        1,
        &crate::engine::Outcome::Interrupted {
            message: "effect unknown".into(),
        },
        0,
    );
    crate::engine::advance(&mut run.state, &run.bundle, 0);
    assert_eq!(run.state.phase, RunPhase::Paused);
    assert_eq!(
        format_run(&run, false),
        format!(
            "{} create status=paused revision=2\n  needs decision: main.call (Interrupted) effect unknown",
            run.id
        )
    );
}

#[test]
fn format_run_shows_a_run_message_only_when_there_is_one() {
    let context = context("/ws");
    let mut run = submit_and_advance(&context, TOOL_FLOW);
    assert_eq!(
        format_run(&run, true),
        format!(
            "{} create status=running revision=2\n  main Steps Pending attempts=0\
             \n  main.call Tool Running attempts=1",
            run.id
        )
    );
    run.state.message = "deadline exceeded".into();
    assert_eq!(
        format_run(&run, false),
        format!(
            "{} create status=running revision=2 message=\"deadline exceeded\"",
            run.id
        )
    );
}
