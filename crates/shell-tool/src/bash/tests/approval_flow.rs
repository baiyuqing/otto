//! Tests for `approval_spec` refusals, `apply_approval`, `execute_approved`
//! and a cancelled read-access request.

use super::*;
use otto_sandbox::control::FakeSandbox;
use otto_sandbox::info::SandboxInfo;

mod network;

const APPROVAL_UNAVAILABLE: &str = "approval is unavailable or command/justification is missing";

/// The hex SHA-256 of zero bytes: the configuration version of a missing file.
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn approving_tool(workspace: &Workspace, executor: &Arc<FakeExecutor>) -> BashTool {
    let approvals = Arc::new(BashApprovals::new(executor.clone(), Vec::new()));
    bash(workspace, executor.clone(), &[], 1024, &[]).with_approvals("s1", approvals)
}

fn refusal(tool: &BashTool, arguments: &serde_json::Value) -> ToolResult {
    match tool.approval_spec(&raw(&arguments.to_string())) {
        Err(result) => result,
        Ok(spec) => panic!(
            "approval_spec accepted {arguments}: {:?}",
            spec.map(|spec| spec.title)
        ),
    }
}

fn assert_argument_error(result: &ToolResult, message: &str) {
    assert_eq!(result.content, message);
    assert!(result.is_error);
    assert_eq!(
        outcome(result).effect_certainty,
        otto_core::model::EffectCertainty::NotStarted
    );
}

fn escalated(command: &str, justification: &str) -> serde_json::Value {
    json!({
        "command": command,
        "sandbox_permissions": "require_escalated",
        "justification": justification,
    })
}

#[test]
fn approval_spec_refuses_escalation_without_approvals_a_command_or_a_justification() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::default());
    let plain = bash(&workspace, executor.clone(), &[], 1024, &[]);
    let tool = approving_tool(&workspace, &executor);

    let no_approvals = refusal(&plain, &escalated("git status", "inspect the branch"));
    assert_argument_error(&no_approvals, APPROVAL_UNAVAILABLE);
    let blank_command = refusal(&tool, &escalated("   ", "inspect the branch"));
    assert_argument_error(&blank_command, APPROVAL_UNAVAILABLE);
    let blank_justification = refusal(&tool, &escalated("git status", "  "));
    assert_argument_error(&blank_justification, APPROVAL_UNAVAILABLE);

    let arguments = escalated("git status", "inspect the branch").to_string();
    let spec = tool
        .approval_spec(&raw(&arguments))
        .unwrap()
        .expect("a complete escalation needs approval");
    assert_eq!(spec.title, "Run this command once outside the sandbox?");
    assert_eq!(spec.reason, "inspect the branch");
}

#[test]
fn approval_spec_refuses_a_read_path_without_grant_control() {
    let (_dir, workspace) = temp_workspace();
    let read = tempfile::tempdir().unwrap();
    let read = read.path().canonicalize().unwrap();
    let executor = Arc::new(FakeExecutor::default());
    let tool = approving_tool(&workspace, &executor);
    let arguments = json!({
        "command": "cat x",
        "sandbox_read_path": read.to_str().unwrap(),
        "justification": "read x",
    });
    let result = refusal(&tool, &arguments);
    assert_argument_error(&result, "persistent sandbox read approval is unavailable");
}

#[test]
fn approval_spec_versions_a_missing_config_and_refuses_an_unreadable_one() {
    let (_dir, workspace) = temp_workspace();
    let config_dir = tempfile::tempdir().unwrap();
    let executor = Arc::new(FakeExecutor::default());
    let control = FakeSandbox::new(SandboxInfo::default(), SandboxInfo::default(), None).0;
    let arguments = escalated("git status", "inspect the branch");

    let missing = approving_tool(&workspace, &executor)
        .with_grant_control(config_dir.path().join("config.toml"), control.clone());
    let spec = missing
        .approval_spec(&raw(&arguments.to_string()))
        .unwrap()
        .expect("escalation needs approval");
    let version: serde_json::Value = serde_json::from_str(&spec.version).unwrap();
    assert_eq!(version["config"], EMPTY_SHA256);

    // Reading a directory fails with an error other than NotFound.
    let unreadable = approving_tool(&workspace, &executor)
        .with_grant_control(config_dir.path().to_path_buf(), control);
    let result = refusal(&unreadable, &arguments);
    assert_argument_error(&result, "configuration is unavailable");
}

#[tokio::test]
async fn a_cancelled_read_access_request_is_refused_without_a_pending_request() {
    let (_dir, workspace) = temp_workspace();
    let read = tempfile::tempdir().unwrap();
    let read = read.path().canonicalize().unwrap();
    let executor = Arc::new(FakeExecutor::default());
    let approvals = Arc::new(BashApprovals::new(executor.clone(), Vec::new()));
    let tool =
        bash(&workspace, executor.clone(), &[], 1024, &[]).with_approvals("s1", approvals.clone());
    let arguments = json!({
        "command": "cat x",
        "sandbox_read_path": read.to_str().unwrap(),
        "justification": "read x",
    })
    .to_string();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let result = tool.execute(&raw(&arguments), &cancel).await;
    assert_argument_error(&result, "sandbox read approval is unavailable or cancelled");
    assert_eq!(approvals.pending_count("s1"), 0);
    assert_eq!(executor.calls(), 0);
}

fn approval_request(version: &str) -> otto_core::approval::Request {
    otto_core::approval::Request {
        options: Vec::new(),
        schema_version: 1,
        id: "a1".into(),
        revision: 1,
        kind: otto_core::approval::Kind::Authorization,
        authority: otto_core::approval::Authority::Consent,
        scope: otto_core::approval::Scope {
            workspace: "/workspace".into(),
            session_id: "s1".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: otto_core::approval::Subject {
            tool_call_id: "call".into(),
            source: "sandbox".into(),
            id: "op".into(),
            version: version.into(),
            details: String::new(),
        },
        title: String::new(),
        reason: String::new(),
        persistent: true,
        blocking: true,
        created_at: 1,
        expires_at: Some(2),
        state: otto_core::approval::State::Approved,
        decision: None,
        application: otto_core::approval::ApplicationState::Applying,
        application_error: String::new(),
        review: None,
    }
}

struct GrantFixture {
    _config_dir: tempfile::TempDir,
    _read: tempfile::TempDir,
    config: PathBuf,
    read_path: String,
    reloads: Arc<Mutex<usize>>,
    tool: BashTool,
}

fn grant_fixture(workspace: &Workspace) -> GrantFixture {
    let config_dir = tempfile::tempdir().unwrap();
    let config = config_dir.path().join("config.toml");
    let read = tempfile::tempdir().unwrap();
    let read_path = read.path().canonicalize().unwrap();
    let (control, reloads) = FakeSandbox::new(SandboxInfo::default(), SandboxInfo::default(), None);
    let executor = Arc::new(FakeExecutor::default());
    let tool = approving_tool(workspace, &executor).with_grant_control(config.clone(), control);
    GrantFixture {
        _config_dir: config_dir,
        _read: read,
        config,
        read_path: read_path.to_str().unwrap().to_owned(),
        reloads,
        tool,
    }
}

fn read_arguments(path: &str) -> String {
    json!({"command": "cat x", "sandbox_read_path": path, "justification": "read x"}).to_string()
}

#[tokio::test]
async fn apply_approval_needs_approvals() {
    let (_dir, workspace) = temp_workspace();
    let tool = bash(
        &workspace,
        Arc::new(FakeExecutor::default()),
        &[],
        1024,
        &[],
    );
    let applied = tool
        .apply_approval(
            &raw(r#"{"command":"true"}"#),
            &CancellationToken::new(),
            &approval_request("{}"),
        )
        .await;
    assert_eq!(applied, Err("approval unavailable".to_owned()));
}

#[tokio::test]
async fn apply_approval_without_a_read_path_changes_no_configuration() {
    let (_dir, workspace) = temp_workspace();
    let fixture = grant_fixture(&workspace);
    let applied = fixture
        .tool
        .apply_approval(
            &raw(&escalated("git status", "inspect the branch").to_string()),
            &CancellationToken::new(),
            &approval_request("{}"),
        )
        .await;
    assert_eq!(applied, Ok(()));
    assert!(!fixture.config.exists());
    assert_eq!(*fixture.reloads.lock().unwrap(), 0);
}

#[tokio::test]
async fn apply_approval_saves_the_approved_read_path_and_reloads() {
    let (_dir, workspace) = temp_workspace();
    let fixture = grant_fixture(&workspace);
    let arguments = raw(&read_arguments(&fixture.read_path));
    let spec = fixture
        .tool
        .approval_spec(&arguments)
        .unwrap()
        .expect("a read path needs approval");
    let applied = fixture
        .tool
        .apply_approval(
            &arguments,
            &CancellationToken::new(),
            &approval_request(&spec.version),
        )
        .await;
    assert_eq!(applied, Ok(()));
    let saved = otto_config_store::load_required(&fixture.config).unwrap();
    assert_eq!(saved.sandbox.read_paths, vec![fixture.read_path.clone()]);
    assert_eq!(*fixture.reloads.lock().unwrap(), 1);
}

#[tokio::test]
async fn apply_approval_refuses_a_read_path_other_than_the_approved_one() {
    let (_dir, workspace) = temp_workspace();
    let fixture = grant_fixture(&workspace);
    let version = json!({"config": EMPTY_SHA256, "path": "/otto-test-other-path"}).to_string();
    let applied = fixture
        .tool
        .apply_approval(
            &raw(&read_arguments(&fixture.read_path)),
            &CancellationToken::new(),
            &approval_request(&version),
        )
        .await;
    assert_eq!(applied, Err("read path changed after approval".to_owned()));
    assert!(!fixture.config.exists());
    assert_eq!(*fixture.reloads.lock().unwrap(), 0);
}

#[tokio::test]
async fn network_consent_binds_the_host_and_command_without_escalating() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::chunks(&[], &[]));
    let tool = approving_tool(&workspace, &executor);
    let args = serde_json::json!({"command":"git push", "sandbox_network_destination":"code.example:443", "justification":"publish the branch"});
    let arguments = raw(&args.to_string());
    let spec = tool.approval_spec(&arguments).unwrap().unwrap();
    assert_eq!(spec.authority, otto_core::approval::Authority::Consent);
    assert!(!spec.persistent);
    assert!(spec.title.contains("external state") && spec.title.contains("code.example:443"));
    let details: serde_json::Value = serde_json::from_str(&spec.details).unwrap();
    assert_eq!(details["sandboxed"], true);
    assert_eq!(details["network_destination"], "code.example:443");
    for (field, value) in [
        ("sandbox_network_destination", "*.example:443"),
        ("sandbox_permissions", "require_escalated"),
        ("sandbox_read_path", "/tmp"),
        ("justification", ""),
    ] {
        let mut bad = args.clone();
        bad[field] = value.into();
        assert!(refusal(&tool, &bad).is_error);
    }
    let cancel = CancellationToken::new();
    assert!(tool.execute(&arguments, &cancel).await.is_error);
    assert_eq!(executor.calls(), 0);
    let operation_id = otto_core::model::OperationId::new("op_test").unwrap();
    let result = tool
        .execute_approved(
            otto_core::tool::ToolCall {
                tool_call_id: "call",
                operation_id: &operation_id,
                name: "bash",
                arguments: &arguments,
                attempt: 1,
            },
            &cancel,
            &approval_request(&spec.version),
        )
        .await;
    assert!(!result.is_error);
    assert_eq!(
        executor.requests()[0].network_destination.as_deref(),
        Some("code.example:443")
    );
    assert!(!run(&tool, "pwd").await.is_error);
    assert!(executor.requests()[1].network_destination.is_none());
}

#[tokio::test]
async fn execute_approved_runs_a_gated_command_without_another_approval() {
    let (_dir, workspace) = temp_workspace();
    let executor = Arc::new(FakeExecutor::chunks(&["removed build\n"], &[]));
    let tool = approving_tool(&workspace, &executor);
    let arguments = raw(r#"{"command":"rm -rf build"}"#);
    let spec = tool
        .approval_spec(&arguments)
        .unwrap()
        .expect("a destructive command needs approval");
    let operation_id = otto_core::model::OperationId::new("op_test").unwrap();
    let result = tool
        .execute_approved(
            otto_core::tool::ToolCall {
                tool_call_id: "call",
                operation_id: &operation_id,
                name: "bash",
                arguments: &arguments,
                attempt: 1,
            },
            &CancellationToken::new(),
            &approval_request(&spec.version),
        )
        .await;
    assert!(!result.is_error, "{result:?}");
    assert_eq!(
        result.content,
        "stdout:\nremoved build\n\nstderr:\n\nexit_code: 0"
    );
    assert_eq!(executor.calls(), 1);
}
