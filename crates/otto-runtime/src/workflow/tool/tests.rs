use super::*;
use crate::fixtures::subagent_doubles::{
    FakeProvider, assistant_text, assistant_tool_call, match_any,
};
use crate::workflow::conversation_tests::{
    FakeExecutor, controller, fixture, session, through_approvals,
};
use crate::workflow::{RunStatus, Store, WorkflowStore};
use otto_core::model::{BlockType, OperationId, Usage};
use otto_core::session::Session;
use std::sync::atomic::{AtomicUsize, Ordering};

fn approvals() -> Arc<crate::approval::Service> {
    Arc::new(crate::approval::Service::in_memory().unwrap())
}
fn untimed_budget() -> Arc<otto_core::agent::budget::SessionBudgetCell> {
    Arc::new(otto_core::agent::budget::SessionBudgetCell::new(
        otto_core::agent::budget::untimed(),
    ))
}

async fn invoke(tool: &dyn Tool, arguments: &str, operation: &str) -> ToolResult {
    let arguments = RawValue::from_string(arguments.into()).unwrap();
    let operation = OperationId::new(operation).unwrap();
    tool.execute_call(
        ToolCall {
            tool_call_id: "provider-call",
            operation_id: &operation,
            name: &tool.definition().name,
            arguments: &arguments,
            attempt: 1,
        },
        &CancellationToken::new(),
    )
    .await
}
async fn approved_call(
    tool: &dyn Tool,
    arguments: &str,
    operation: &str,
    request: &otto_core::approval::Request,
) -> ToolResult {
    let arguments = RawValue::from_string(arguments.into()).unwrap();
    let operation = OperationId::new(operation).unwrap();
    tool.execute_approved(
        ToolCall {
            tool_call_id: "provider-call",
            operation_id: &operation,
            name: &tool.definition().name,
            arguments: &arguments,
            attempt: 1,
        },
        &CancellationToken::new(),
        request,
    )
    .await
}
#[tokio::test]
async fn strict_schemas_bounds_trusted_identity_and_no_session_guidance() {
    let (dir, catalog) = fixture();
    let owner = controller(
        Arc::new(Store::open_in_memory()),
        catalog,
        crate::fixtures::shared_workspace(),
        dir.path(),
    );
    let parent = Parent::new(
        ControllerSlot::Ready(owner.clone()),
        "source".into(),
        false,
        untimed_budget(),
        Default::default(),
    );
    let tools = parent.tools();
    let service = approvals();
    let approved = through_approvals(parent.tools(), &service, "source");
    assert_eq!(tools.len(), 4);
    for tool in &tools {
        assert!(
            crate::subagent::runner::EXCLUDED_CHILD_TOOLS
                .contains(&tool.definition().name.as_str())
        );
        assert!(
            invoke(tool.as_ref(), r#"{"workspace":"/escape"}"#, "op")
                .await
                .is_error
        );
        assert!(
            tool.execute(
                &RawValue::from_string("{}".into()).unwrap(),
                &CancellationToken::new()
            )
            .await
            .is_error
        );
    }
    let inspected = invoke(
        tools[1].as_ref(),
        r#"{"name":"documentation-review"}"#,
        "inspect",
    )
    .await;
    assert!(!inspected.is_error);
    assert!(inspected.content.contains("read_only"));
    let long = json!({"name":"documentation-review","input":"é".repeat(32769)});
    assert!(
        invoke(tools[2].as_ref(), &long.to_string(), "too-long")
            .await
            .is_error
    );
    let result = invoke(
        approved[2].as_ref(),
        r#"{"name":"documentation-review","input":"scope"}"#,
        "start",
    )
    .await;
    assert!(!result.is_error, "{}", result.content);
    assert!(
        result
            .content
            .contains("asynchronous conversational delivery is unavailable")
    );
    let value: serde_json::Value = serde_json::from_str(&result.content).unwrap();
    let run_id = value["run_id"].as_str().unwrap();
    owner.wait(run_id).await.unwrap();
    let status = invoke(
        tools[3].as_ref(),
        &json!({"run_id":run_id}).to_string(),
        "status",
    )
    .await;
    assert!(status.content.contains("waiting"));
    assert!(status.content.contains("requests"));
    // A replay of the approved operation returns its run.
    let request = service
        .events(crate::fixtures::shared_workspace(), Some("source"), 0)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .request;
    let replay = approved_call(
        tools[2].as_ref(),
        r#"{"name":"documentation-review","input":"scope"}"#,
        "start",
        &request,
    )
    .await;
    assert!(!replay.is_error, "{}", replay.content);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&replay.content).unwrap()["run_id"],
        value["run_id"]
    );
    // A call without an approval never creates a run, even when the
    // definition exists when it executes.
    let unapproved = invoke(
        tools[2].as_ref(),
        r#"{"name":"documentation-review","input":"scope"}"#,
        "unapproved",
    )
    .await;
    assert!(unapproved.is_error);
    assert!(
        unapproved
            .content
            .contains("was not discovered when this call was admitted"),
        "{}",
        unapproved.content
    );
    assert_eq!(owner.list().unwrap().len(), 1);
    let missing = Parent::new(
        ControllerSlot::Ready(controller(
            Arc::new(Store::open_in_memory()),
            crate::workflow::Catalog::default(),
            crate::fixtures::shared_workspace(),
            dir.path(),
        )),
        "source".into(),
        false,
        untimed_budget(),
        Default::default(),
    );
    let missing_tools = missing.tools();
    let arguments = RawValue::from_string(r#"{"name":"removed","input":"scope"}"#.into()).unwrap();
    assert!(
        missing_tools[2]
            .approval_spec_async(&arguments, &CancellationToken::new())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        invoke(missing_tools[2].as_ref(), arguments.get(), "new-operation")
            .await
            .is_error,
        "missing definition must never bypass admission to create a new run"
    );
    let huge = bounded(json!({"output":"\u{0001}".repeat(100000)}));
    assert!(
        huge.content.len() <= 65536,
        "whole tool output hard bound must survive JSON escaping"
    );
    assert!(huge.content.contains("truncated"));
    owner.close().await;
}
#[tokio::test]
async fn non_parent_service_guard_cannot_be_bypassed_by_direct_controller_call() {
    let (dir, catalog) = fixture();
    let store = Arc::new(Store::open_in_memory());
    let owner = controller(
        store.clone(),
        catalog,
        crate::fixtures::shared_workspace(),
        dir.path(),
    );
    let result =
        crate::subagent::provenance::non_parent(owner.start("documentation-review", "scope")).await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("children and workflow steps")
    );
    let result = crate::subagent::provenance::non_parent(owner.start_parent(
        "documentation-review",
        "scope",
        "forged",
        "op",
        otto_core::agent::budget::RootBudget::new(
            "root",
            Default::default(),
            otto_core::agent::budget::untimed(),
        ),
        crate::workflow::service::StartAdmission::Approved {
            definition_hash: &owner.inspect("documentation-review").unwrap().hash,
        },
    ))
    .await;
    assert!(result.is_err());
    assert!(
        store
            .list_runs(
                crate::fixtures::shared_workspace(),
                &crate::workflow::ListQuery::all()
            )
            .unwrap()
            .is_empty()
    );
}
#[tokio::test]
async fn fake_provider_conversation_discovers_inspects_starts_and_preserves_human_gate() {
    let (dir, catalog) = fixture();
    let store = Arc::new(Store::open_in_memory());
    let owner = controller(
        store.clone(),
        catalog,
        crate::fixtures::shared_workspace(),
        dir.path(),
    );
    let source = session("source");
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            assistant_tool_call("list", "workflow_list", "{}", Usage::default()),
            assistant_tool_call(
                "inspect",
                "workflow_inspect",
                r#"{"name":"documentation-review"}"#,
                Usage::default(),
            ),
            assistant_tool_call(
                "start",
                "workflow_start",
                r#"{"name":"documentation-review","input":"installation instructions"}"#,
                Usage::default(),
            ),
            assistant_text(
                "Started the review; the acceptance gate remains human-owned.",
                Usage::default(),
            ),
        ],
    );
    let parent = Parent::new(
        ControllerSlot::Ready(owner.clone()),
        source.header().id.clone(),
        true,
        untimed_budget(),
        Default::default(),
    );
    let runner = crate::runtime::builder::Runner::scripted_with_tools(
        source.clone(),
        provider.clone(),
        Arc::new(crate::subagent::tasks::Tasks::new()),
        through_approvals(parent.tools(), &approvals(), &source.header().id),
    );
    runner
        .run(
            "Run the documented review",
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(provider.requests().len(), 4);
    let runs = store
        .origin_runs(crate::fixtures::shared_workspace(), "source")
        .unwrap();
    assert_eq!(runs.len(), 1);
    let run = owner.wait(&runs[0]).await.unwrap();
    assert_eq!(run.status, RunStatus::Waiting);
    let requests = owner.requests(&run.id).unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].status, "pending");
    assert!(
        source
            .messages()
            .iter()
            .flat_map(|m| &m.blocks)
            .any(|block| block.block_type == BlockType::ToolResult
                && block.tool_call_id == "start"
                && block.text.contains(&run.id))
    );
    owner.close().await;
    runner.close();
}
#[test]
fn workflow_guidance_tracks_available_tools_and_preserves_run_handoffs() {
    let parent = Parent::new(
        ControllerSlot::Unavailable(Box::new(Composer {
            calls: Arc::default(),
            failures: usize::MAX,
            controller: None,
        })),
        "source".into(),
        false,
        untimed_budget(),
        Default::default(),
    );
    let mut definitions = parent
        .tools()
        .iter()
        .map(|t| t.definition())
        .collect::<Vec<_>>();
    let policy = |tools: &[otto_core::model::ToolDefinition]| {
        let prompt = crate::runtime::prompt::system_prompt_for(
            tools,
            Default::default(),
            "openai-compatible",
            "",
            "",
        );
        prompt
            .split_once("<workflow_selection>")
            .and_then(|(_, rest)| rest.split_once("</workflow_selection>"))
            .map(|(policy, _)| policy.to_owned())
    };
    for missing in 0..definitions.len() {
        let mut partial = definitions.clone();
        partial.remove(missing);
        assert!(policy(&partial).is_none());
    }
    let without_agent = policy(&definitions).expect("workflow tools enable guidance");
    for required in [
        "inspect before starting",
        "returned run_id",
        "request_id",
        "human approval route",
        "workflow_status once",
        "do not poll",
        "no-session runs get no durable asynchronous notices",
    ] {
        assert!(
            without_agent.contains(required),
            "missing workflow guidance: {required}"
        );
    }
    assert!(!without_agent.contains("Delegate"));
    let mut agent = definitions[0].clone();
    agent.name = "agent".into();
    definitions.push(agent);
    assert!(
        policy(&definitions)
            .unwrap()
            .contains("Delegate independent exploratory work")
    );
}

/// A composer that fails its first `failures` calls with the lock error and
/// then returns `controller` after a pause, so two calls overlap.
struct Composer {
    calls: Arc<AtomicUsize>,
    failures: usize,
    controller: Option<Arc<Controller>>,
}
#[async_trait::async_trait]
impl Compose for Composer {
    async fn compose(&self) -> Result<Arc<Controller>, String> {
        if self.calls.fetch_add(1, Ordering::SeqCst) < self.failures {
            return Err("workflow runtime is already active for this workspace".into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        self.controller
            .clone()
            .ok_or_else(|| "no controller".into())
    }
}
#[tokio::test]
async fn a_failed_composition_is_tried_again_and_concurrent_calls_compose_once() {
    let (dir, catalog) = fixture();
    let owner = controller(
        Arc::new(Store::open_in_memory()),
        catalog,
        crate::fixtures::shared_workspace(),
        dir.path(),
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let parent = Parent::new(
        ControllerSlot::Unavailable(Box::new(Composer {
            calls: Arc::clone(&calls),
            failures: 1,
            controller: Some(owner.clone()),
        })),
        "source".into(),
        false,
        untimed_budget(),
        Default::default(),
    );
    let tools = parent.tools();
    let failed = invoke(tools[0].as_ref(), "{}", "list-1").await;
    assert!(failed.is_error);
    assert!(
        failed.content.contains(
            "Workflow controller unavailable: workflow runtime is already active for this workspace"
        ),
        "{}",
        failed.content
    );
    assert!(
        failed
            .content
            .contains("the next workflow call tries again")
    );
    let (list, inspect) = tokio::join!(
        invoke(tools[0].as_ref(), "{}", "list-2"),
        invoke(
            tools[1].as_ref(),
            r#"{"name":"documentation-review"}"#,
            "inspect"
        ),
    );
    assert!(!list.is_error, "{}", list.content);
    assert!(!inspect.is_error, "{}", inspect.content);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "the failed call and one composition shared by both concurrent calls"
    );
    assert!(!invoke(tools[0].as_ref(), "{}", "list-3").await.is_error);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        2,
        "a ready slot never composes"
    );
    owner.close().await;
}
#[tokio::test]
async fn an_approval_starts_only_the_definition_it_named() {
    let (dir, _) = fixture();
    let workflows = dir.path().join(".otto/workflows");
    let owner = Controller::new(
        Arc::new(Store::open_in_memory()),
        crate::workflow::service::DiskDefinitions::new(
            vec![workflows.clone()],
            vec![dir.path().join(".otto/agents")],
        ),
        Arc::new(FakeExecutor),
        crate::fixtures::shared_workspace().into(),
        dir.path().join("transcripts"),
        crate::workflow::RuntimeIdentity::default(),
        1,
    );
    let parent = Parent::new(
        ControllerSlot::Ready(owner.clone()),
        "source".into(),
        false,
        untimed_budget(),
        Default::default(),
    );
    let service = approvals();
    let approved = through_approvals(parent.tools(), &service, "source");
    let start = r#"{"name":"documentation-review","input":"scope"}"#;
    let first = invoke(approved[2].as_ref(), start, "first").await;
    assert!(!first.is_error, "{}", first.content);
    let request = service
        .events(crate::fixtures::shared_workspace(), Some("source"), 0)
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .request;
    let path = workflows.join("documentation-review.toml");
    let edited = std::fs::read_to_string(&path)
        .unwrap()
        .replace("Report findings only.", "Report findings and severities.");
    std::fs::write(&path, edited).unwrap();
    // The approval of the earlier definition does not start the edited one.
    let stale = approved_call(parent.tools()[2].as_ref(), start, "stale", &request).await;
    assert!(stale.is_error);
    assert!(
        stale.content.contains("changed after approval"),
        "{}",
        stale.content
    );
    assert_eq!(owner.list().unwrap().len(), 1);
    // A new approval names the edited definition and starts it.
    let second = invoke(approved[2].as_ref(), start, "second").await;
    assert!(!second.is_error, "{}", second.content);
    let run_id = serde_json::from_str::<serde_json::Value>(&second.content).unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        owner.get(&run_id).unwrap().definition.steps[0]
            .prompt
            .contains("Report findings and severities.")
    );
    owner.close().await;
}
