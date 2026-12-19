//! Tests for the registry accessors, the authorization dispatch loop of
//! `Registry::execute_within_scope` and the `ToolExecutor` batch and turn
//! policies. Every tool here is a fake; the approval service is in memory.

use super::*;
use crate::testutil::raw;
use crate::{ApprovalSpec, definition, text_result};
use otto_core::approval::{ApplicationState, Authority, BatchControl, Request, Scope, State};
use otto_core::model::OperationId;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const NOT_APPROVED_SUFFIX: &str =
    " Choose a safer path or obtain a concrete user decision before continuing.";
const SUBJECT_CHANGED: &str = "Approval subject changed before dispatch; request approval again.";

fn scope() -> Scope {
    Scope {
        workspace: "/workspace".into(),
        session_id: "session".into(),
        task_id: String::new(),
        run_id: String::new(),
    }
}

fn operation_id() -> OperationId {
    serde_json::from_str(r#""op_dispatch_test""#).unwrap()
}

#[derive(Clone)]
struct Spec {
    version: &'static str,
    source: &'static str,
    authority: Authority,
    details: &'static str,
    persistent: bool,
}

const BASE: Spec = Spec {
    version: "v1",
    source: "test",
    authority: Authority::Bounded,
    details: "one",
    persistent: false,
};

impl Spec {
    fn build(&self) -> ApprovalSpec {
        ApprovalSpec {
            version: self.version.into(),
            source: self.source.into(),
            authority: self.authority,
            title: "Approve?".into(),
            reason: "test".into(),
            details: self.details.into(),
            persistent: self.persistent,
        }
    }
}

/// A tool that asks for authorization. The first `approval_spec_async` call
/// returns `first`, every later call returns `later`. When `supersede` is
/// set, the second call marks the stored request superseded before it
/// returns, so the registry's `NotStarted -> Applying` claim conflicts.
struct ApprovingTool {
    name: &'static str,
    first: Spec,
    later: Spec,
    supersede: Option<Arc<otto_approval::Service>>,
    result: ToolResult,
    spec_calls: Arc<AtomicUsize>,
    executed: Arc<AtomicUsize>,
}

impl ApprovingTool {
    fn new(first: Spec, later: Spec) -> Self {
        Self {
            name: "approving",
            first,
            later,
            supersede: None,
            result: text_result("ran"),
            spec_calls: Arc::new(AtomicUsize::new(0)),
            executed: Arc::new(AtomicUsize::new(0)),
        }
    }
}

#[async_trait::async_trait]
impl Tool for ApprovingTool {
    fn definition(&self) -> ToolDefinition {
        definition(self.name, "", serde_json::json!({"type": "object"}))
    }

    async fn approval_spec_async(
        &self,
        _arguments: &serde_json::value::RawValue,
        _cancel: &CancellationToken,
    ) -> Result<Option<ApprovalSpec>, ToolResult> {
        let call = self.spec_calls.fetch_add(1, Ordering::SeqCst);
        if call == 0 {
            return Ok(Some(self.first.build()));
        }
        if call == 1
            && let Some(service) = &self.supersede
        {
            let request = only_request(service);
            service.supersede_unstarted(&request).expect("supersede");
        }
        Ok(Some(self.later.build()))
    }

    async fn execute(
        &self,
        _arguments: &serde_json::value::RawValue,
        _cancel: &CancellationToken,
    ) -> ToolResult {
        self.executed.fetch_add(1, Ordering::SeqCst);
        self.result.clone()
    }
}

/// The single request the service holds for `scope()`, as currently stored.
fn only_request(service: &otto_approval::Service) -> Request {
    let events = service.events("/workspace", Some("session"), 0).unwrap();
    let id = events
        .first()
        .expect("one approval request")
        .request
        .id
        .clone();
    service.get(&id, "/workspace", Some("session")).unwrap()
}

async fn run(registry: &Registry, name: &str) -> ToolExecution {
    let id = operation_id();
    let arguments = raw("{}");
    registry
        .execute(
            ToolCall {
                tool_call_id: "call",
                operation_id: &id,
                name,
                arguments: &arguments,
                attempt: 1,
            },
            &CancellationToken::new(),
        )
        .await
}

fn approving_registry(tool: ApprovingTool, service: &Arc<otto_approval::Service>) -> Registry {
    Registry::new(vec![Box::new(tool)])
        .unwrap()
        .with_approval(Arc::clone(service), scope())
}

#[test]
fn tools_returns_every_registered_tool_in_order() {
    let registry = Registry::new(vec![
        Box::new(ApprovingTool::new(BASE, BASE)),
        Box::new(YieldingTool("second", true)),
    ])
    .unwrap();
    let names: Vec<String> = registry
        .tools()
        .iter()
        .map(|tool| tool.definition().name)
        .collect();
    assert_eq!(names, ["approving", "second"]);
}

#[test]
fn approval_binding_returns_the_bound_service_scope_and_origin() {
    let registry = Registry::new(Vec::new()).unwrap();
    assert!(registry.approval_binding().is_none());

    let service = Arc::new(otto_approval::Service::in_memory().unwrap());
    let origin = Arc::new(otto_session::origin::TurnOrigin::default());
    let registry =
        registry.with_approval_origin(Arc::clone(&service), scope(), Some(Arc::clone(&origin)));
    let (bound_service, bound_scope, bound_origin) =
        registry.approval_binding().expect("approval binding");
    assert!(Arc::ptr_eq(&bound_service, &service));
    assert_eq!(bound_scope, scope());
    assert!(Arc::ptr_eq(&bound_origin.expect("origin"), &origin));
}

#[tokio::test]
async fn an_authorization_request_expires_600_seconds_after_creation() {
    let service = Arc::new(otto_approval::Service::in_memory().unwrap());
    let registry = approving_registry(ApprovingTool::new(BASE, BASE), &service);
    let before = chrono::Utc::now().timestamp();
    let execution = run(&registry, "approving").await;
    let after = chrono::Utc::now().timestamp();
    assert_eq!(execution.result.content, "ran");

    let request = only_request(&service);
    let expires_at = request.expires_at.expect("expiry");
    assert!(
        (before + 600..=after + 600).contains(&expires_at),
        "expires_at {expires_at} outside [{}, {}]",
        before + 600,
        after + 600
    );
}

#[tokio::test]
async fn approved_successful_call_records_applied() {
    let service = Arc::new(otto_approval::Service::in_memory().unwrap());
    let registry = approving_registry(ApprovingTool::new(BASE, BASE), &service);
    let execution = run(&registry, "approving").await;
    assert!(!execution.result.is_error, "{}", execution.result.content);
    assert_eq!(
        execution.outcome.effect_certainty,
        EffectCertainty::Completed
    );
    let request = only_request(&service);
    assert_eq!(request.state, State::Approved);
    assert_eq!(request.application, ApplicationState::Applied);
    assert_eq!(request.application_error, "");
}

#[tokio::test]
async fn approved_failing_call_records_failed() {
    let service = Arc::new(otto_approval::Service::in_memory().unwrap());
    let mut tool = ApprovingTool::new(BASE, BASE);
    tool.result = ToolResult::error("tool failed");
    let registry = approving_registry(tool, &service);
    let execution = run(&registry, "approving").await;
    assert_eq!(execution.result.content, "tool failed");
    let request = only_request(&service);
    assert_eq!(request.application, ApplicationState::Failed);
    assert_eq!(
        request.application_error,
        "Operation did not complete successfully."
    );
}

#[tokio::test]
async fn approved_call_with_unknown_effect_records_unknown() {
    let service = Arc::new(otto_approval::Service::in_memory().unwrap());
    let mut tool = ApprovingTool::new(BASE, BASE);
    tool.result = ToolResult::error("lost").transport_unknown();
    let registry = approving_registry(tool, &service);
    let execution = run(&registry, "approving").await;
    assert_eq!(execution.outcome.effect_certainty, EffectCertainty::Unknown);
    let request = only_request(&service);
    assert_eq!(request.application, ApplicationState::Unknown);
}

/// Runs an approving tool whose second spec differs from the first in one
/// field and asserts that dispatch is refused before the tool runs.
async fn assert_changed_subject_is_refused(later: Spec) {
    let service = Arc::new(otto_approval::Service::in_memory().unwrap());
    let tool = ApprovingTool::new(BASE, later);
    let executed = Arc::clone(&tool.executed);
    let registry = approving_registry(tool, &service);
    let execution = run(&registry, "approving").await;
    assert!(execution.result.is_error);
    assert_eq!(execution.result.content, SUBJECT_CHANGED);
    assert_eq!(
        execution.outcome.effect_certainty,
        EffectCertainty::NotStarted
    );
    assert_eq!(executed.load(Ordering::SeqCst), 0);
    assert_eq!(only_request(&service).state, State::Superseded);
}

#[tokio::test]
async fn a_changed_version_alone_is_refused() {
    assert_changed_subject_is_refused(Spec {
        version: "v2",
        ..BASE
    })
    .await;
}

#[tokio::test]
async fn a_changed_details_alone_is_refused() {
    assert_changed_subject_is_refused(Spec {
        details: "two",
        ..BASE
    })
    .await;
}

#[tokio::test]
async fn a_changed_source_alone_is_refused() {
    assert_changed_subject_is_refused(Spec {
        source: "other",
        ..BASE
    })
    .await;
}

#[tokio::test]
async fn a_changed_authority_alone_is_refused() {
    assert_changed_subject_is_refused(Spec {
        authority: Authority::Boundary,
        ..BASE
    })
    .await;
}

#[tokio::test]
async fn a_changed_persistence_alone_is_refused() {
    assert_changed_subject_is_refused(Spec {
        persistent: true,
        ..BASE
    })
    .await;
}

#[tokio::test]
async fn a_rejection_reports_the_user_feedback() {
    let service = Arc::new(otto_approval::Service::in_memory().unwrap());
    let human = Spec {
        authority: Authority::Boundary,
        ..BASE
    };
    let tool = ApprovingTool::new(human.clone(), human);
    let executed = Arc::clone(&tool.executed);
    let registry = approving_registry(tool, &service);

    let decide = async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let events = service.events("/workspace", Some("session"), 0).unwrap();
            if let Some(change) = events.first() {
                let request = service
                    .get(&change.request.id, "/workspace", Some("session"))
                    .unwrap();
                if request.state == State::Pending {
                    service
                        .decide(
                            &request.id,
                            &request.scope,
                            request.revision,
                            false,
                            "writes outside the project",
                            &otto_approval::Actor::local("test"),
                        )
                        .expect("decide");
                    return;
                }
            }
            assert!(tokio::time::Instant::now() < deadline, "no pending request");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let (execution, ()) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(run(&registry, "approving"), decide)
    })
    .await
    .expect("dispatch finishes");

    let request = only_request(&service);
    assert_eq!(request.state, State::Rejected);
    // No reviewer is registered, so the request carries no assessment and
    // the reported reason is the user's decision feedback.
    assert!(
        request
            .review
            .as_ref()
            .is_none_or(|review| review.assessment.is_none())
    );
    assert_eq!(
        execution.result.content,
        format!("Operation was not approved: writes outside the project{NOT_APPROVED_SUFFIX}")
    );
    assert_eq!(
        execution.outcome.effect_certainty,
        EffectCertainty::NotStarted
    );
    assert_eq!(executed.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_claim_conflict_on_a_request_no_longer_approved_reports_not_approved() {
    let service = Arc::new(otto_approval::Service::in_memory().unwrap());
    let mut tool = ApprovingTool::new(BASE, BASE);
    tool.supersede = Some(Arc::clone(&service));
    let executed = Arc::clone(&tool.executed);
    let registry = approving_registry(tool, &service);

    let execution = tokio::time::timeout(Duration::from_secs(20), run(&registry, "approving"))
        .await
        .expect("dispatch finishes");

    let request = only_request(&service);
    assert_eq!(request.state, State::Superseded);
    assert_eq!(request.application, ApplicationState::NotStarted);
    // The superseded request keeps the automatic bounded-authority decision
    // and has no review assessment, so the reason is that decision's feedback.
    assert!(request.review.as_ref().unwrap().assessment.is_none());
    let decision = request.decision.as_ref().expect("automatic decision");
    assert_eq!(decision.transport, "bounded-authority");
    assert!(!decision.feedback.trim().is_empty());
    assert_eq!(
        execution.result.content,
        format!(
            "Operation was not approved: {}{NOT_APPROVED_SUFFIX}",
            decision.feedback
        )
    );
    assert_eq!(
        execution.outcome.effect_certainty,
        EffectCertainty::NotStarted
    );
    assert_eq!(executed.load(Ordering::SeqCst), 0);
}

/// A tool with a fixed name that reports `yields` from `Tool::yields_turn`
/// and `Replan` from `Tool::batch_control`.
struct YieldingTool(&'static str, bool);

#[async_trait::async_trait]
impl Tool for YieldingTool {
    fn definition(&self) -> ToolDefinition {
        definition(self.0, "", serde_json::json!({"type": "object"}))
    }

    fn yields_turn(&self) -> bool {
        self.1
    }

    fn batch_control(&self) -> BatchControl {
        BatchControl::Replan
    }

    async fn execute(
        &self,
        _arguments: &serde_json::value::RawValue,
        _cancel: &CancellationToken,
    ) -> ToolResult {
        text_result("ok")
    }
}

fn execution(
    is_error: bool,
    disposition: OperationDisposition,
    certainty: EffectCertainty,
) -> ToolExecution {
    ToolExecution {
        result: if is_error {
            ToolResult::error("failed")
        } else {
            text_result("ok")
        },
        outcome: outcome(disposition, certainty),
    }
}

fn plain(name: &'static str) -> Box<dyn Tool + Send + Sync> {
    Box::new(ApprovingTool {
        name,
        ..ApprovingTool::new(BASE, BASE)
    })
}

#[test]
fn batch_control_replans_a_refused_bash_or_mcp_call_under_approval() {
    let service = Arc::new(otto_approval::Service::in_memory().unwrap());
    let registry = Registry::new(vec![
        plain("bash"),
        plain("mcp__server__tool"),
        plain("read"),
    ])
    .unwrap()
    .with_approval(service, scope());
    let refused = execution(
        true,
        OperationDisposition::Error,
        EffectCertainty::NotStarted,
    );
    assert_eq!(
        registry.batch_control("bash", &refused),
        BatchControl::Replan
    );
    assert_eq!(
        registry.batch_control("mcp__server__tool", &refused),
        BatchControl::Replan
    );
    // Another tool name keeps the tool's own control.
    assert_eq!(
        registry.batch_control("read", &refused),
        BatchControl::Continue
    );

    // A successful bash call is not refused.
    let succeeded = execution(
        false,
        OperationDisposition::Succeeded,
        EffectCertainty::Completed,
    );
    assert_eq!(
        registry.batch_control("bash", &succeeded),
        BatchControl::Continue
    );
    // A failed bash call that started is not a refusal.
    let started = execution(
        true,
        OperationDisposition::Error,
        EffectCertainty::Completed,
    );
    assert_eq!(
        registry.batch_control("bash", &started),
        BatchControl::Continue
    );
}

#[test]
fn batch_control_without_approval_uses_the_tool_control() {
    let registry = Registry::new(vec![
        plain("bash"),
        Box::new(YieldingTool("confirm", false)),
    ])
    .unwrap();
    let refused = execution(
        true,
        OperationDisposition::Error,
        EffectCertainty::NotStarted,
    );
    assert_eq!(
        registry.batch_control("bash", &refused),
        BatchControl::Continue
    );
    assert_eq!(
        registry.batch_control("confirm", &refused),
        BatchControl::Replan
    );
    assert_eq!(
        registry.batch_control("missing", &refused),
        BatchControl::Continue
    );
}

#[test]
fn yields_turn_only_after_a_completed_success_of_a_yielding_tool() {
    let registry = Registry::new(vec![
        Box::new(YieldingTool("yielding", true)),
        Box::new(YieldingTool("plain", false)),
    ])
    .unwrap();
    let ok = execution(
        false,
        OperationDisposition::Succeeded,
        EffectCertainty::Completed,
    );
    assert!(registry.yields_turn("yielding", &ok));
    assert!(!registry.yields_turn("plain", &ok));
    assert!(!registry.yields_turn("missing", &ok));

    let cases = [
        (
            true,
            OperationDisposition::Error,
            EffectCertainty::Completed,
        ),
        (
            false,
            OperationDisposition::Error,
            EffectCertainty::Completed,
        ),
        (
            true,
            OperationDisposition::Succeeded,
            EffectCertainty::Completed,
        ),
        (
            false,
            OperationDisposition::Succeeded,
            EffectCertainty::Unknown,
        ),
        (
            false,
            OperationDisposition::Cancelled,
            EffectCertainty::NotStarted,
        ),
    ];
    for (is_error, disposition, certainty) in cases {
        let execution = execution(is_error, disposition, certainty);
        assert!(
            !registry.yields_turn("yielding", &execution),
            "{is_error} {disposition:?} {certainty:?}"
        );
    }
}
