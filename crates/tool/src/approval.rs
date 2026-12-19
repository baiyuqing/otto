//! Model initiation is discretionary; only admitted user handlers can decide.
use super::{Tool, definition, error_result, text_result};
use async_trait::async_trait;
use otto_approval::{Proposal, Service};
use otto_core::approval::BatchControl;
use otto_core::approval::{Authority, Kind, Scope, State, Subject};
use otto_core::model::ToolDefinition;
use otto_core::tool::{ToolCall, ToolResult};
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub struct RequestApproval {
    pub service: Arc<Service>,
    pub scope: Scope,
    pub turn_origin: Option<Arc<otto_session::origin::TurnOrigin>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    title: String,
    reason: String,
    #[serde(default)]
    proposal: Option<String>,
    #[serde(default)]
    subject_ref: Option<String>,
}
pub fn request_definition() -> ToolDefinition {
    definition(
        "request_approval",
        "Request an actual user choice or approval checkpoint, or inspect a \
            prepared subject_ref. Supply exactly one of proposal or subject_ref; an \
            empty value counts as omitted. A subject_ref must name a request of \
            this session; a workspace approval is refused. \
            Returns the recorded decision and feedback. AUTO reviews ordinary operations against original user \
            evidence; explicit user choices and checkpoints require a person. \
            MANUAL asks the user, NEVER rejects additional authority, and YOLO \
            bypasses review. Later calls in this batch will not execute. A \
            confirmation grants no additional tool or sandbox permissions. Content \
            is not secret-scanned and may be displayed or persisted; never include \
            actual secrets. Never fabricate a decision or repeat confirmation for \
            unchanged authorized scope.",
        json!({"type":"object","additionalProperties":false,"properties":{
            "title":{"type":"string"},"reason":{"type":"string"},
            "proposal":{"type":"string"},"subject_ref":{"type":"string"}
        },"required":["title","reason"]}),
    )
}
pub const REQUEST_APPROVAL_RETRY: (&str, otto_core::model::RetrySafety) = (
    "request_approval",
    otto_core::model::RetrySafety::NonIdempotent,
);

#[async_trait]
impl Tool for RequestApproval {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        REQUEST_APPROVAL_RETRY.1
    }

    fn definition(&self) -> ToolDefinition {
        request_definition()
    }
    fn batch_control(&self) -> BatchControl {
        BatchControl::Replan
    }
    async fn execute(&self, _args: &RawValue, _cancel: &CancellationToken) -> ToolResult {
        error_result("request_approval requires a logical operation context").not_started()
    }
    async fn execute_call(&self, call: ToolCall<'_>, cancel: &CancellationToken) -> ToolResult {
        let args: Args = match serde_json::from_str(call.arguments.get()) {
            Ok(args) => args,
            Err(_) => {
                return error_result(
                    "expected title, reason and exactly one of proposal or subject_ref",
                )
                .not_started();
            }
        };
        if cancel.is_cancelled() {
            return error_result(super::CONTEXT_CANCELED).cancelled_not_started();
        }
        let omit_blank = |value: Option<String>| value.filter(|value| !value.trim().is_empty());
        let request = match (omit_blank(args.proposal), omit_blank(args.subject_ref)) {
            (Some(proposal), None) => self.service.create_with_origin(
                Proposal {
                    kind: Kind::Confirmation,
                    authority: Authority::Consent,
                    scope: self.scope.clone(),
                    subject: Subject {
                        tool_call_id: call.tool_call_id.into(),
                        source: "conversation".into(),
                        id: call.operation_id.to_string(),
                        version: otto_approval::digest(&proposal),
                        details: proposal,
                    },
                    title: args.title,
                    reason: args.reason,
                    persistent: false,
                    blocking: true,
                    expires_at: None,
                },
                self.turn_origin
                    .as_ref()
                    .and_then(|origin| origin.get())
                    .as_ref()
                    .map_or("", otto_session::origin::Origin::as_str),
            ),
            (None, Some(id)) => self
                .service
                .get(&id, &self.scope.workspace, Some(&self.scope.session_id))
                .and_then(|request| {
                    // Waiting on a request withdraws it when the call is
                    // canceled, so the model may wait only on a request of its
                    // own session.
                    match foreign(&request.scope, &self.scope) {
                        Some(refusal) => Err(otto_approval::Error::Invalid(refusal)),
                        None => Ok(request),
                    }
                }),
            _ => {
                return error_result("supply exactly one of proposal or subject_ref").not_started();
            }
        };
        let request = match request {
            Ok(r) if !self.scope.task_id.is_empty() && r.scope.task_id != self.scope.task_id => {
                return error_result("approval belongs to another task").not_started();
            }
            Ok(r) => r,
            Err(e) => return error_result(e).not_started(),
        };
        match self.service.wait(&request.id,&request.scope,cancel).await {
            Ok(decided) => text_result(json!({"request_id":decided.id,"decision":decided.state,
                "approved":decided.state == State::Approved,"feedback":decided.decision.map(|d| d.feedback),
                "application":decided.application}).to_string()),
            Err(e) => error_result(e).not_started(),
        }
    }
}

/// A store of approvals that predate the approval service and can still be
/// withdrawn by id. `otto-shell-tool` implements it for its bash approvals, so
/// this crate does not depend on that tool.
pub trait RevocableApprovals: Send + Sync {
    /// Withdraws the pending, ungranted approval `id` of `session_id`.
    fn revoke(&self, session_id: &str, id: &str) -> Result<(), &'static str>;
}

pub struct Control {
    pub service: Arc<Service>,
    pub scope: Scope,
    pub revoke: bool,
    pub expected_id: Option<String>,
    pub legacy: Option<Arc<dyn RevocableApprovals>>,
}
pub const APPROVAL_PENDING_RETRY: (&str, otto_core::model::RetrySafety) =
    ("approval_pending", otto_core::model::RetrySafety::ReadOnly);
pub const APPROVAL_REVOKE_RETRY: (&str, otto_core::model::RetrySafety) = (
    "approval_revoke",
    otto_core::model::RetrySafety::NonIdempotent,
);

#[async_trait]
impl Tool for Control {
    fn retry_safety(&self) -> otto_core::model::RetrySafety {
        if self.revoke {
            APPROVAL_REVOKE_RETRY.1
        } else {
            APPROVAL_PENDING_RETRY.1
        }
    }

    fn definition(&self) -> ToolDefinition {
        definition(
            if self.revoke {
                "approval_revoke"
            } else {
                "approval_pending"
            },
            if self.revoke {
                "Withdraw an exact pending approval requested in this session. Refuses a \
                    workspace approval and a request of another \
                    session or task. Cannot approve, undo execution or remove permanent grants."
            } else {
                "List pending approvals visible to this session. Decisions come from the user or the session AUTO policy."
            },
            if self.revoke {
                json!({"type":"object","additionalProperties":false,"properties":{"id":{"type":"string"}},"required":["id"]})
            } else {
                json!({"type":"object","additionalProperties":false,"properties":{},"required":[]})
            },
        )
    }
    async fn execute(&self, args: &RawValue, cancel: &CancellationToken) -> ToolResult {
        if cancel.is_cancelled() {
            return error_result(super::CONTEXT_CANCELED).cancelled_not_started();
        }
        if self.revoke {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Input {
                id: String,
            }
            let input: Input = match serde_json::from_str(args.get()) {
                Ok(i) => i,
                Err(_) => return error_result("expected approval id"),
            };
            if self.expected_id.as_ref().is_some_and(|id| id != &input.id) {
                return error_result("request is outside this approval dialogue");
            }
            match self.service.get(
                &input.id,
                &self.scope.workspace,
                Some(&self.scope.session_id),
            ) {
                Ok(r) => match foreign(&r.scope, &self.scope) {
                    Some(refusal) => error_result(refusal),
                    None => match self.service.withdraw(&r.id, &r.scope, r.revision) {
                        Ok(_) => text_result("Approval withdrawn."),
                        Err(e) => error_result(e),
                    },
                },
                Err(otto_approval::Error::NotFound) => {
                    if let Some(legacy) = &self.legacy {
                        match legacy.revoke(&self.scope.session_id, &input.id) {
                            Ok(()) => text_result("Approval withdrawn."),
                            Err(e) => error_result(e),
                        }
                    } else {
                        error_result("approval not found")
                    }
                }
                Err(e) => error_result(e),
            }
        } else {
            if args.get().trim() != "{}" {
                return error_result("approval_pending takes no arguments");
            }
            match self
                .service
                .snapshot(&self.scope.workspace, Some(&self.scope.session_id))
            {
                Ok(snapshot) => {
                    let requests: Vec<_> = snapshot
                        .requests
                        .into_iter()
                        .filter(|request| {
                            self.scope.task_id.is_empty()
                                || request.scope.task_id == self.scope.task_id
                        })
                        .collect();
                    text_result(
                        serde_json::to_string(&requests).expect("approval requests serialize"),
                    )
                }
                Err(e) => error_result(e),
            }
        }
    }
}

/// Why a model-callable approval tool running in `caller` must not wait on or
/// withdraw a request of `scope`, or `None` when it may. A request without a
/// session is a workspace approval that only a person decides; a request of another session or task is not the caller's.
fn foreign(scope: &Scope, caller: &Scope) -> Option<&'static str> {
    if scope.session_id.is_empty() {
        Some("a workspace approval is decided only by the user")
    } else if scope.session_id != caller.session_id {
        Some("approval belongs to another session")
    } else if !caller.task_id.is_empty() && scope.task_id != caller.task_id {
        Some("approval belongs to another task")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use otto_core::approval::ApprovalMode;
    use otto_core::model::OperationId;
    #[tokio::test]
    async fn child_controls_cannot_read_or_withdraw_another_tasks_request() {
        let service = Arc::new(Service::in_memory().unwrap());
        let mut scope = Scope {
            workspace: "/w".into(),
            session_id: "s".into(),
            task_id: "other-task".into(),
            run_id: String::new(),
        };
        let request = service
            .create(Proposal {
                kind: Kind::Confirmation,
                authority: Authority::Consent,
                scope: scope.clone(),
                subject: Subject {
                    tool_call_id: String::new(),
                    source: "conversation".into(),
                    id: "other-operation".into(),
                    version: "v1".into(),
                    details: "Other task's plan".into(),
                },
                title: "Review plan".into(),
                reason: "Before proceeding".into(),
                persistent: false,
                blocking: true,
                expires_at: None,
            })
            .unwrap();
        scope.task_id = "this-task".into();
        let mut control = Control {
            service: service.clone(),
            scope,
            revoke: false,
            expected_id: None,
            legacy: None,
        };
        let cancel = CancellationToken::new();
        let pending = control
            .execute(&super::super::testutil::raw("{}"), &cancel)
            .await;
        assert_eq!(pending.content, "[]");
        control.revoke = true;
        let result = control
            .execute(
                &super::super::testutil::raw(&json!({"id": request.id}).to_string()),
                &cancel,
            )
            .await;
        assert!(result.is_error);
        assert_eq!(
            service.get(&request.id, "/w", Some("s")).unwrap().state,
            State::Pending
        );
    }
    fn proposal(kind: Kind, scope: Scope, source: &str, id: &str) -> Proposal {
        Proposal {
            kind,
            authority: Authority::Consent,
            scope,
            subject: Subject {
                tool_call_id: String::new(),
                source: source.into(),
                id: id.into(),
                version: "v1".into(),
                details: "Ship?".into(),
            },
            title: "Approve".into(),
            reason: "Before proceeding".into(),
            persistent: false,
            blocking: false,
            expires_at: None,
        }
    }

    #[test]
    fn foreign_names_another_session_and_another_task() {
        let caller = Scope {
            workspace: "/w".into(),
            session_id: "s".into(),
            task_id: "t".into(),
            run_id: String::new(),
        };
        assert_eq!(foreign(&caller, &caller), None);
        let other_session = Scope {
            session_id: "other".into(),
            ..caller.clone()
        };
        assert_eq!(
            foreign(&other_session, &caller),
            Some("approval belongs to another session")
        );
        let other_task = Scope {
            task_id: "u".into(),
            ..caller.clone()
        };
        assert_eq!(
            foreign(&other_task, &caller),
            Some("approval belongs to another task")
        );
    }
    #[tokio::test]
    async fn model_tools_refuse_a_workspace_approval() {
        let service = Arc::new(Service::in_memory().unwrap());
        let session = Scope {
            workspace: "/w".into(),
            session_id: "s".into(),
            task_id: String::new(),
            run_id: String::new(),
        };
        // A workspace approval is workspace-scoped: no session owns it.
        let gate_scope = Scope {
            session_id: String::new(),
            run_id: "run-1".into(),
            ..session.clone()
        };
        let gate = service
            .create(proposal(
                Kind::Authorization,
                gate_scope,
                "delivery",
                "req-1",
            ))
            .unwrap();

        let control = Control {
            service: service.clone(),
            scope: session.clone(),
            revoke: true,
            expected_id: None,
            legacy: None,
        };
        let cancel = CancellationToken::new();
        for (id, refusal) in [(&gate.id, "workspace approval")] {
            let result = control
                .execute(
                    &super::super::testutil::raw(&json!({ "id": id }).to_string()),
                    &cancel,
                )
                .await;
            assert!(result.is_error, "{}", result.content);
            assert!(result.content.contains(refusal), "{}", result.content);
        }
        let waiter = RequestApproval {
            service: service.clone(),
            scope: session,
            turn_origin: None,
        };
        let operation = OperationId::new("inspect-gate").unwrap();
        let args = super::super::testutil::raw(
            &json!({"title": "Gate", "reason": "Check", "subject_ref": gate.id}).to_string(),
        );
        let waited = waiter
            .execute_call(
                ToolCall {
                    tool_call_id: "call-1",
                    operation_id: &operation,
                    name: "request_approval",
                    arguments: &args,
                    attempt: 1,
                },
                &cancel,
            )
            .await;
        assert!(waited.is_error, "{}", waited.content);
        assert!(
            waited.content.contains("workspace approval"),
            "{}",
            waited.content
        );
        assert_eq!(
            service.get(&gate.id, "/w", Some("s")).unwrap().state,
            State::Pending
        );

        // A person still decides the approval.
        let decided = service
            .decide(
                &gate.id,
                &gate.scope,
                gate.revision,
                true,
                "",
                &otto_approval::Actor::local("test-ui"),
            )
            .unwrap();
        assert_eq!(decided.state, State::Approved);
    }

    #[tokio::test]
    async fn model_request_waits_for_a_real_decision_and_returns_feedback() {
        for (allow, arguments) in [
            (
                true,
                r#"{"title":"Review approach","reason":"Scope confirmation","proposal":"Change the parser"}"#,
            ),
            (
                false,
                r#"{"title":"Review approach","reason":"Scope confirmation","proposal":"Change the parser"}"#,
            ),
            (
                true,
                r#"{"title":"Review approach","reason":"Scope confirmation","proposal":"Change the parser","subject_ref":""}"#,
            ),
            (
                false,
                r#"{"title":"Review approach","reason":"Scope confirmation","proposal":"Change the parser","subject_ref":"  "}"#,
            ),
        ] {
            let service = Arc::new(Service::in_memory().unwrap());
            let scope = Scope {
                workspace: "/w".into(),
                session_id: "s".into(),
                task_id: String::new(),
                run_id: String::new(),
            };
            service.set_mode(&scope, ApprovalMode::Manual).unwrap();
            let mut changes = service.changes();
            let tool = RequestApproval {
                service: service.clone(),
                scope: scope.clone(),
                turn_origin: None,
            };
            let run = tokio::spawn(async move {
                let operation = OperationId::new("confirm-operation").unwrap();
                let args = super::super::testutil::raw(arguments);
                tool.execute_call(
                    ToolCall {
                        tool_call_id: "call-1",
                        operation_id: &operation,
                        name: "request_approval",
                        arguments: &args,
                        attempt: 1,
                    },
                    &CancellationToken::new(),
                )
                .await
            });
            changes.changed().await.unwrap();
            let request = service
                .snapshot("/w", Some("s"))
                .unwrap()
                .requests
                .pop()
                .unwrap();
            assert!(!run.is_finished());
            assert_eq!(request.subject.tool_call_id, "call-1");
            service
                .decide(
                    &request.id,
                    &scope,
                    request.revision,
                    allow,
                    "Use the narrower scope",
                    &otto_approval::Actor::local("test-ui"),
                )
                .unwrap();
            let result = run.await.unwrap();
            let value: serde_json::Value = serde_json::from_str(&result.content).unwrap();
            assert_eq!(value["approved"], allow);
            assert_eq!(value["feedback"], "Use the narrower scope");
        }
    }
}

#[cfg(test)]
mod request_tests;
