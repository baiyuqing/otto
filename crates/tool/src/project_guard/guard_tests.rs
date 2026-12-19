//! Tests for `Guard::for_config`, `Guard::arguments`, `Guard::tools` and the
//! forwarding of every `Tool` method through `Guarded`.
use super::*;
use otto_core::approval::{Authority, BatchControl, Kind, Scope, Subject};
use otto_core::model::OperationId;
use serde_json::json;

const ESCALATED: &str = r#"{"sandbox_permissions":"require_escalated","command":"echo outside"}"#;
const SANDBOX_REFUSAL: &str = "Managed policy prohibits execution outside the sandbox.";

/// A guard that checks no trust and does not require the sandbox, so it
/// admits every call.
fn open_guard() -> Guard {
    Guard {
        home: "/unused".into(),
        workspace: "/unused".into(),
        user: "/unused".into(),
        check_trust: false,
        expected_digest: None,
        require_sandbox: false,
    }
}

fn sandbox_guard() -> Guard {
    Guard {
        require_sandbox: true,
        ..open_guard()
    }
}

fn raw(json: &str) -> Box<RawValue> {
    RawValue::from_string(json.into()).unwrap()
}

fn spec(title: &str) -> ApprovalSpec {
    ApprovalSpec {
        version: "v1".into(),
        source: "probe".into(),
        authority: Authority::Bounded,
        title: title.into(),
        reason: "test".into(),
        details: "details".into(),
        persistent: false,
    }
}

/// A fake whose every overridable method returns a value that differs from
/// the `Tool` default, so a wrapper that drops a call is visible.
struct Probe {
    name: &'static str,
    yields: bool,
}

#[async_trait::async_trait]
impl Tool for Probe {
    fn definition(&self) -> ToolDefinition {
        super::super::definition(self.name, "probe", json!({"type":"object"}))
    }
    fn yields_turn(&self) -> bool {
        self.yields
    }
    fn batch_control(&self) -> BatchControl {
        BatchControl::Replan
    }
    fn with_write_scope(
        &self,
        _scope: &otto_sandbox::WriteScope,
    ) -> Option<Box<dyn Tool + Send + Sync>> {
        Some(Box::new(Probe {
            name: "probe_scoped",
            yields: self.yields,
        }))
    }
    fn approval_spec(&self, _: &RawValue) -> Result<Option<ApprovalSpec>, ToolResult> {
        Ok(Some(spec("sync spec")))
    }
    async fn approval_spec_async(
        &self,
        _: &RawValue,
        _: &CancellationToken,
    ) -> Result<Option<ApprovalSpec>, ToolResult> {
        Ok(Some(spec("async spec")))
    }
    async fn apply_approval(
        &self,
        _: &RawValue,
        _: &CancellationToken,
        _: &otto_core::approval::Request,
    ) -> Result<(), String> {
        Err("probe refused the approval".into())
    }
    async fn execute(&self, _: &RawValue, _: &CancellationToken) -> ToolResult {
        ToolResult::error("execute must not be reached")
    }
    async fn execute_call(&self, call: ToolCall<'_>, _: &CancellationToken) -> ToolResult {
        ToolResult {
            content: format!("execute_call {}", call.arguments.get()),
            ..Default::default()
        }
    }
    async fn execute_approved(
        &self,
        call: ToolCall<'_>,
        _: &CancellationToken,
        approval: &otto_core::approval::Request,
    ) -> ToolResult {
        ToolResult {
            content: format!(
                "execute_approved {} {}",
                call.arguments.get(),
                approval.title
            ),
            ..Default::default()
        }
    }
}

/// A fake that keeps the `Tool` default `with_write_scope`, which returns `None`.
struct Unscoped;

#[async_trait::async_trait]
impl Tool for Unscoped {
    fn definition(&self) -> ToolDefinition {
        super::super::definition("unscoped", "test", json!({"type":"object"}))
    }
    async fn execute(&self, _: &RawValue, _: &CancellationToken) -> ToolResult {
        ToolResult::default()
    }
}

fn guarded(guard: Guard, name: &'static str, yields: bool) -> Guarded {
    Guarded {
        guard,
        inner: Box::new(Probe { name, yields }),
    }
}

/// A pending approval request from an in-memory approval service.
fn request() -> otto_core::approval::Request {
    let service = otto_approval::Service::in_memory().unwrap();
    service
        .create(otto_approval::Proposal {
            kind: Kind::Authorization,
            authority: Authority::Bounded,
            scope: Scope {
                workspace: "/w".into(),
                session_id: "s".into(),
                task_id: String::new(),
                run_id: String::new(),
            },
            subject: Subject {
                tool_call_id: "call-1".into(),
                source: "probe".into(),
                id: "subject-1".into(),
                version: "v1".into(),
                details: "Run the probe".into(),
            },
            title: "Run probe".into(),
            reason: "test".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .unwrap()
}

fn file_with_policy(policy: serde_json::Value) -> otto_config::File {
    otto_config::File {
        policy: Some(serde_json::from_value(policy).unwrap()),
        ..Default::default()
    }
}

#[test]
fn for_config_requires_the_sandbox_when_the_policy_sets_require_sandbox_true() {
    let guard = Guard::for_config(
        &file_with_policy(json!({"require_sandbox": true})),
        "/home/test",
        "/work/project",
    )
    .expect("require_sandbox = true installs the guard");
    assert!(guard.require_sandbox);
    assert!(!guard.check_trust);
    assert_eq!(guard.home, PathBuf::from("/home/test"));
    assert_eq!(guard.workspace, PathBuf::from("/work/project"));
    assert_eq!(
        guard.user,
        PathBuf::from("/home/test/.config/otto/config.toml")
    );
    assert_eq!(guard.expected_digest, None);
}

#[test]
fn for_config_requires_the_sandbox_when_the_policy_forces_sandbox_settings() {
    let guard = Guard::for_config(
        &file_with_policy(json!({"force": {"sandbox": {"mode": "workspace-write"}}})),
        "/home/test",
        "/work/project",
    )
    .expect("a forced sandbox table installs the guard");
    assert!(guard.require_sandbox);
    assert!(!guard.check_trust);
}

#[test]
fn for_config_installs_no_guard_without_trust_checks_or_a_sandbox_requirement() {
    for policy in [
        json!({}),
        json!({"require_sandbox": false}),
        json!({"force": {"model": {"name": "m"}}}),
    ] {
        assert!(
            Guard::for_config(&file_with_policy(policy.clone()), "/h", "/w").is_none(),
            "{policy}"
        );
    }
    assert!(Guard::for_config(&otto_config::File::default(), "/h", "/w").is_none());
}

#[test]
fn the_sandbox_requirement_applies_only_to_bash() {
    let escalated = raw(ESCALATED);
    assert_eq!(
        sandbox_guard().arguments("bash", &escalated),
        Err(ToolResult::error(SANDBOX_REFUSAL).not_started())
    );
    assert_eq!(sandbox_guard().arguments("probe", &escalated), Ok(()));
    // Without the managed requirement an escalated bash call passes the guard;
    // the normal approval flow decides it.
    assert_eq!(open_guard().arguments("bash", &escalated), Ok(()));
}

#[test]
fn tools_wraps_every_tool_in_order() {
    let tools = sandbox_guard().tools(vec![
        Box::new(Probe {
            name: "first",
            yields: false,
        }),
        Box::new(Probe {
            name: "bash",
            yields: false,
        }),
    ]);
    let names: Vec<String> = tools.iter().map(|tool| tool.definition().name).collect();
    assert_eq!(names, ["first", "bash"]);
    assert_eq!(
        tools[1].approval_spec(&raw(ESCALATED)).err(),
        Some(ToolResult::error(SANDBOX_REFUSAL).not_started())
    );
}

#[test]
fn guarded_forwards_definition_yields_turn_and_batch_control() {
    let tool = guarded(open_guard(), "probe", true);
    let definition = tool.definition();
    assert_eq!(definition.name, "probe");
    assert_eq!(definition.description, "probe");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(definition.parameters.unwrap().get()).unwrap(),
        json!({"type":"object"})
    );
    assert!(tool.yields_turn());
    assert!(!guarded(open_guard(), "probe", false).yields_turn());
    assert_eq!(tool.batch_control(), BatchControl::Replan);
}

#[test]
fn guarded_write_scope_copy_stays_guarded() {
    let tool = guarded(sandbox_guard(), "bash", false);
    let scoped = tool
        .with_write_scope(&otto_sandbox::WriteScope::PrivateOnly)
        .expect("the inner tool returns a scoped copy");
    assert_eq!(scoped.definition().name, "probe_scoped");
    let none = Guarded {
        guard: open_guard(),
        inner: Box::new(Unscoped),
    };
    assert!(
        none.with_write_scope(&otto_sandbox::WriteScope::PrivateOnly)
            .is_none()
    );
}

#[tokio::test]
async fn guarded_forwards_approval_preparation_and_application() {
    let tool = guarded(open_guard(), "probe", false);
    let arguments = raw("{}");
    let cancel = CancellationToken::new();
    let title = |spec: Result<Option<ApprovalSpec>, ToolResult>| match spec {
        Ok(Some(spec)) => spec.title,
        Ok(None) => "none".into(),
        Err(result) => result.content,
    };
    assert_eq!(title(tool.approval_spec(&arguments)), "sync spec");
    assert_eq!(
        title(tool.approval_spec_async(&arguments, &cancel).await),
        "async spec"
    );
    assert_eq!(
        tool.apply_approval(&arguments, &cancel, &request()).await,
        Err("probe refused the approval".to_owned())
    );
}

#[tokio::test]
async fn guarded_refuses_an_escalated_bash_call_at_every_entry() {
    let tool = guarded(sandbox_guard(), "bash", false);
    let arguments = raw(ESCALATED);
    let cancel = CancellationToken::new();
    let refusal = ToolResult::error(SANDBOX_REFUSAL).not_started();
    assert_eq!(tool.approval_spec(&arguments).err(), Some(refusal.clone()));
    assert_eq!(
        tool.approval_spec_async(&arguments, &cancel).await.err(),
        Some(refusal.clone())
    );
    let approval = request();
    assert_eq!(
        tool.apply_approval(&arguments, &cancel, &approval).await,
        Err(SANDBOX_REFUSAL.to_owned())
    );
    let operation = OperationId::new("guarded-operation").unwrap();
    let call = || ToolCall {
        tool_call_id: "call-1",
        operation_id: &operation,
        name: "bash",
        arguments: &arguments,
        attempt: 1,
    };
    assert_eq!(tool.execute_call(call(), &cancel).await, refusal);
    assert_eq!(
        tool.execute_approved(call(), &cancel, &approval).await,
        refusal
    );
}

#[tokio::test]
async fn guarded_forwards_execute_call_and_execute_approved_to_the_inner_tool() {
    let tool = guarded(open_guard(), "probe", false);
    let arguments = raw(r#"{"value":1}"#);
    let cancel = CancellationToken::new();
    let operation = OperationId::new("guarded-operation").unwrap();
    let call = || ToolCall {
        tool_call_id: "call-1",
        operation_id: &operation,
        name: "probe",
        arguments: &arguments,
        attempt: 1,
    };
    let result = tokio::time::timeout(Duration::from_secs(5), tool.execute_call(call(), &cancel))
        .await
        .unwrap();
    assert_eq!(
        result,
        ToolResult {
            content: r#"execute_call {"value":1}"#.into(),
            ..Default::default()
        }
    );
    let approval = request();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        tool.execute_approved(call(), &cancel, &approval),
    )
    .await
    .unwrap();
    assert_eq!(
        result,
        ToolResult {
            content: r#"execute_approved {"value":1} Run probe"#.into(),
            ..Default::default()
        }
    );
}
