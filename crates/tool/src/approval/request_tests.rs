//! Tests for the `request_approval`, `approval_pending` and `approval_revoke`
//! definitions, `RequestApproval::execute` and `execute_call` task scoping, and
//! `Control::execute` dialogue and task filtering.
use super::*;
use otto_core::approval::ApprovalMode;
use otto_core::model::OperationId;
use std::time::Duration;

fn session_scope() -> Scope {
    Scope {
        workspace: "/w".into(),
        session_id: "s".into(),
        task_id: String::new(),
        run_id: String::new(),
    }
}

fn task_scope(task: &str) -> Scope {
    Scope {
        task_id: task.into(),
        ..session_scope()
    }
}

fn confirmation(scope: Scope, id: &str) -> Proposal {
    Proposal {
        kind: Kind::Confirmation,
        authority: Authority::Consent,
        scope,
        subject: Subject {
            tool_call_id: String::new(),
            source: "conversation".into(),
            id: id.into(),
            version: "v1".into(),
            details: "Change the parser".into(),
        },
        title: "Review approach".into(),
        reason: "Scope confirmation".into(),
        persistent: false,
        blocking: true,
        expires_at: None,
    }
}

fn parameters(definition: &ToolDefinition) -> serde_json::Value {
    serde_json::from_str(definition.parameters.as_ref().unwrap().get()).unwrap()
}

fn raw(json: &str) -> Box<RawValue> {
    super::super::testutil::raw(json)
}

async fn call(tool: &RequestApproval, arguments: &str) -> ToolResult {
    let operation = OperationId::new("confirm-operation").unwrap();
    let args = raw(arguments);
    tokio::time::timeout(
        Duration::from_secs(10),
        tool.execute_call(
            ToolCall {
                tool_call_id: "call-1",
                operation_id: &operation,
                name: "request_approval",
                arguments: &args,
                attempt: 1,
            },
            &CancellationToken::new(),
        ),
    )
    .await
    .expect("the decision arrives within the timeout")
}

/// The JSON `request_approval` returns for a decided request: its id, state,
/// whether it was approved, the user's feedback and the application state.
fn decision_json(decided: &otto_core::approval::Request) -> serde_json::Value {
    json!({
        "request_id": decided.id,
        "decision": decided.state,
        "approved": decided.state == State::Approved,
        "feedback": decided.decision.as_ref().map(|d| d.feedback.clone()),
        "application": decided.application,
    })
}

#[test]
fn request_definition_names_request_approval_and_its_schema() {
    let tool = RequestApproval {
        service: Arc::new(Service::in_memory().unwrap()),
        scope: session_scope(),
        turn_origin: None,
    };
    for definition in [request_definition(), tool.definition()] {
        assert_eq!(definition.name, "request_approval");
        assert!(
            definition
                .description
                .contains("Supply exactly one of proposal or subject_ref"),
            "{}",
            definition.description
        );
        assert_eq!(
            parameters(&definition),
            json!({"type":"object","additionalProperties":false,"properties":{
                "title":{"type":"string"},"reason":{"type":"string"},
                "proposal":{"type":"string"},"subject_ref":{"type":"string"}
            },"required":["title","reason"]})
        );
    }
}

#[test]
fn request_approval_ends_the_batch_for_a_new_provider_step() {
    let tool = RequestApproval {
        service: Arc::new(Service::in_memory().unwrap()),
        scope: session_scope(),
        turn_origin: None,
    };
    assert_eq!(tool.batch_control(), BatchControl::Replan);
}

#[tokio::test]
async fn request_approval_without_an_operation_context_is_refused_before_starting() {
    let service = Arc::new(Service::in_memory().unwrap());
    let tool = RequestApproval {
        service: service.clone(),
        scope: session_scope(),
        turn_origin: None,
    };
    let result = tool
        .execute(
            &raw(r#"{"title":"T","reason":"R","proposal":"P"}"#),
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(
        result,
        error_result("request_approval requires a logical operation context").not_started()
    );
    assert!(
        service
            .snapshot("/w", Some("s"))
            .unwrap()
            .requests
            .is_empty()
    );
}

#[tokio::test]
async fn a_task_scoped_proposal_waits_for_its_own_decision() {
    let service = Arc::new(Service::in_memory().unwrap());
    service
        .set_mode(&session_scope(), ApprovalMode::Manual)
        .unwrap();
    let mut changes = service.changes();
    let tool = RequestApproval {
        service: service.clone(),
        scope: task_scope("t"),
        turn_origin: None,
    };
    let run = tokio::spawn(async move {
        call(
            &tool,
            r#"{"title":"Review approach","reason":"Scope confirmation","proposal":"Change the parser"}"#,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(10), changes.changed())
        .await
        .unwrap()
        .unwrap();
    let request = service
        .snapshot("/w", Some("s"))
        .unwrap()
        .requests
        .pop()
        .unwrap();
    assert_eq!(request.scope.task_id, "t");
    let decided = service
        .decide(
            &request.id,
            &request.scope,
            request.revision,
            true,
            "Proceed",
            &otto_approval::Actor::local("test-ui"),
        )
        .unwrap();
    let result = run.await.unwrap();
    assert!(!result.is_error, "{}", result.content);
    let value: serde_json::Value = serde_json::from_str(&result.content).unwrap();
    assert_eq!(value, decision_json(&decided));
    assert_eq!(value["approved"], true);
    assert_eq!(value["feedback"], "Proceed");
}

#[tokio::test]
async fn a_session_caller_may_wait_on_a_task_request_of_its_session() {
    let service = Arc::new(Service::in_memory().unwrap());
    let request = service
        .create(confirmation(task_scope("x"), "task-operation"))
        .unwrap();
    let decided = service
        .decide(
            &request.id,
            &request.scope,
            request.revision,
            false,
            "Use the narrower scope",
            &otto_approval::Actor::local("test-ui"),
        )
        .unwrap();
    let tool = RequestApproval {
        service: service.clone(),
        scope: session_scope(),
        turn_origin: None,
    };
    let result = call(
        &tool,
        &json!({"title":"Inspect","reason":"Check","subject_ref": request.id}).to_string(),
    )
    .await;
    assert!(!result.is_error, "{}", result.content);
    let value: serde_json::Value = serde_json::from_str(&result.content).unwrap();
    assert_eq!(value, decision_json(&decided));
    assert_eq!(value["approved"], false);
    assert_eq!(value["feedback"], "Use the narrower scope");
}

#[test]
fn control_definitions_name_each_tool_and_its_schema() {
    let service = Arc::new(Service::in_memory().unwrap());
    let control = |revoke| Control {
        service: service.clone(),
        scope: session_scope(),
        revoke,
        expected_id: None,
        legacy: None,
    };
    let revoke = control(true).definition();
    assert_eq!(revoke.name, "approval_revoke");
    assert!(
        revoke
            .description
            .starts_with("Withdraw an exact pending approval requested in this session."),
        "{}",
        revoke.description
    );
    assert_eq!(
        parameters(&revoke),
        json!({"type":"object","additionalProperties":false,"properties":{"id":{"type":"string"}},"required":["id"]})
    );
    let pending = control(false).definition();
    assert_eq!(pending.name, "approval_pending");
    assert!(
        pending
            .description
            .starts_with("List pending approvals visible to this session."),
        "{}",
        pending.description
    );
    assert_eq!(
        parameters(&pending),
        json!({"type":"object","additionalProperties":false,"properties":{},"required":[]})
    );
}

#[tokio::test]
async fn revoke_in_a_dialogue_withdraws_only_the_dialogue_request() {
    let service = Arc::new(Service::in_memory().unwrap());
    let dialogue = service
        .create(confirmation(session_scope(), "dialogue-operation"))
        .unwrap();
    let other = service
        .create(confirmation(session_scope(), "other-operation"))
        .unwrap();
    let control = Control {
        service: service.clone(),
        scope: session_scope(),
        revoke: true,
        expected_id: Some(dialogue.id.clone()),
        legacy: None,
    };
    let cancel = CancellationToken::new();
    let refused = control
        .execute(&raw(&json!({"id": other.id}).to_string()), &cancel)
        .await;
    assert_eq!(
        refused,
        error_result("request is outside this approval dialogue")
    );
    assert_eq!(
        service.get(&other.id, "/w", Some("s")).unwrap().state,
        State::Pending
    );
    let withdrawn = control
        .execute(&raw(&json!({"id": dialogue.id}).to_string()), &cancel)
        .await;
    assert_eq!(withdrawn, text_result("Approval withdrawn."));
    assert_eq!(
        service.get(&dialogue.id, "/w", Some("s")).unwrap().state,
        State::Withdrawn
    );
}

#[tokio::test]
async fn pending_lists_every_session_request_or_only_the_callers_task() {
    let service = Arc::new(Service::in_memory().unwrap());
    let session_request = service
        .create(confirmation(session_scope(), "session-operation"))
        .unwrap();
    let task_request = service
        .create(confirmation(task_scope("x"), "task-operation"))
        .unwrap();
    let listed = |scope: Scope| {
        let control = Control {
            service: service.clone(),
            scope,
            revoke: false,
            expected_id: None,
            legacy: None,
        };
        async move {
            let result = control.execute(&raw("{}"), &CancellationToken::new()).await;
            assert!(!result.is_error, "{}", result.content);
            let requests: Vec<otto_core::approval::Request> =
                serde_json::from_str(&result.content).unwrap();
            let mut ids: Vec<String> = requests.into_iter().map(|r| r.id).collect();
            ids.sort();
            ids
        }
    };
    let mut both = vec![session_request.id.clone(), task_request.id.clone()];
    both.sort();
    assert_eq!(listed(session_scope()).await, both);
    assert_eq!(listed(task_scope("x")).await, vec![task_request.id.clone()]);
    assert_eq!(listed(task_scope("y")).await, Vec::<String>::new());
}
