//! Hook runtime behavior that needs a runtime: source snapshots, input limits,
//! sandbox error mapping, redacted failure logs, placeholder expansion by package
//! format and custom tool calls.
use super::*;
use crate::{Snapshot, plugin_package::Fixture};
use otto_sandbox::{Executor, FilesystemMode, NetworkMode, Policy, direct::DirectDriver};
use std::fs;
use std::sync::Mutex;

fn direct_executor(workspace: &Path) -> Arc<dyn CommandExecutor> {
    Arc::new(
        Executor::new(
            Arc::new(DirectDriver::new()),
            Policy {
                filesystem: FilesystemMode::Unconfined,
                network: NetworkMode::Allow,
            },
            workspace,
        )
        .unwrap(),
    )
}

fn execution(workspace: &Path, executor: Arc<dyn CommandExecutor>) -> Execution {
    Execution {
        executor: Some(executor),
        environment: vec!["PATH=/usr/bin:/bin".into()],
        package_environment: Default::default(),
        workspace: workspace.to_path_buf(),
        guard: None,
        secrets: vec!["test-private-value".into()],
        logger: Arc::new(otto_log::Logger::discard()),
    }
}

fn workspace() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = fs::canonicalize(dir.path()).unwrap();
    (dir, path)
}

fn hook(command: &[&str]) -> Hook {
    Hook {
        command: command.iter().map(|arg| arg.to_string()).collect(),
        timeout: "5s".into(),
        matcher: Vec::new(),
        lua: None,
    }
}

fn shell_hook(script: &str) -> Hook {
    hook(&["/bin/sh", "-c", script])
}

fn standalone(root: &Path, hooks: otto_config::plugins::Hooks) -> Arc<Runtime> {
    Runtime::new(
        &Default::default(),
        root,
        &hooks,
        execution(root, direct_executor(root)),
    )
    .unwrap()
}

#[test]
fn has_hooks_reports_whether_any_hook_is_configured() {
    let (_guard, root) = workspace();
    assert!(!standalone(&root, Default::default()).has_hooks());
    let configured = otto_config::plugins::Hooks {
        turn_end: vec![shell_hook("true")],
        ..Default::default()
    };
    assert!(standalone(&root, configured).has_hooks());
}

#[tokio::test]
async fn a_workspace_hook_source_runs_while_unchanged_and_fails_once_changed() {
    let (_guard, root) = workspace();
    fs::write(
        root.join("hook.sh"),
        "read input; printf '%s' '{\"notice\":\"v1\"}'\n",
    )
    .unwrap();
    let runtime = standalone(
        &root,
        otto_config::plugins::Hooks {
            before_prompt: vec![hook(&["/bin/sh", "hook.sh"])],
            ..Default::default()
        },
    );
    let bound = runtime.bind(super::tests::binding(), None);
    let response = bound
        .run("before_prompt", json!({}), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(response.notice.as_deref(), Some("v1"));
    fs::write(
        root.join("hook.sh"),
        "read input; printf '%s' '{\"notice\":\"v2\"}'\n",
    )
    .unwrap();
    assert_eq!(
        bound
            .run("before_prompt", json!({}), &CancellationToken::new())
            .await
            .unwrap_err(),
        "plugin source changed or project trust revoked; restart after review"
    );
}

/// Pad one field in a secret-free fixture to the requested compact JSON line size.
fn input_of_length(mut data: Value, key: &str, length: usize) -> Value {
    data["data"][key] = json!("");
    let base = data.to_string().len() + 1;
    data["data"][key] = json!("a".repeat(length - base));
    assert_eq!(data.to_string().len() + 1, length);
    data
}

fn assert_input_line(input: &[u8], expected: &Value) {
    let json = input.strip_suffix(b"\n").expect("newline-terminated input");
    assert!(!json.contains(&b'\n'), "expected one JSON line");
    assert!(
        serde_json::from_slice::<Value>(json).unwrap() == *expected,
        "hook input JSON did not match the expected payload"
    );
}

#[test]
fn hook_input_keeps_the_turn_up_to_1_mib_and_drops_it_only_above() {
    let (_guard, root) = workspace();
    let runtime = standalone(&root, Default::default());
    let small =
        json!({"event": "turn_end", "data": {"status": "success", "turn": {"messages": []}}});
    assert_input_line(&runtime.redacted_input(&small).unwrap(), &small);
    let largest = input_of_length(small.clone(), "turn", MAX_INPUT);
    let input = runtime.redacted_input(&largest).unwrap();
    assert_eq!(input.len(), MAX_INPUT);
    assert_input_line(&input, &largest);
    let oversized = input_of_length(small, "turn", MAX_INPUT + 1);
    assert_input_line(
        &runtime.redacted_input(&oversized).unwrap(),
        &json!({"event": "turn_end", "data": {"status": "success", "turn_omitted": "size"}}),
    );
    let no_turn = json!({"event": "turn_end", "data": {}});
    let largest = input_of_length(no_turn.clone(), "status", MAX_INPUT);
    let input = runtime.redacted_input(&largest).unwrap();
    assert_eq!(input.len(), MAX_INPUT);
    assert_input_line(&input, &largest);
    let oversized = input_of_length(no_turn, "status", MAX_INPUT + 1);
    assert_eq!(
        runtime.redacted_input(&oversized).unwrap_err().message,
        "plugin input exceeds 1 MiB"
    );
    let secret = json!({"data": {"status": "test-private-value"}});
    let redacted = String::from_utf8(runtime.redacted_input(&secret).unwrap()).unwrap();
    assert!(!redacted.contains("test-private-value"), "{redacted}");
}

/// Returns `error` from every execution without starting a process.
struct FailingExecutor {
    error: otto_sandbox::Error,
}
#[async_trait::async_trait]
impl CommandExecutor for FailingExecutor {
    async fn execute(
        &self,
        _request: Request,
        _streams: Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (otto_sandbox::ExitStatus, Result<(), otto_sandbox::Error>) {
        (Default::default(), Err(self.error.clone()))
    }
}

#[tokio::test]
async fn sandbox_errors_map_to_unavailable_cancelled_or_failed() {
    use otto_sandbox::Error;
    let unavailable = "plugin command unavailable";
    for (error, expected) in [
        (Error::Closed, unavailable),
        (Error::InvalidRequest, unavailable),
        (Error::UnsupportedPolicy, unavailable),
        (
            Error::Unavailable(otto_sandbox::UnavailableReason::RuntimeFailure),
            unavailable,
        ),
        (Error::EnvironmentUnsafe, unavailable),
        (Error::ChildLaunch, unavailable),
        (Error::Cancelled, "plugin command cancelled"),
        (Error::ChildWait, "plugin command failed"),
        (Error::WriteScopeUnsupported, "plugin command failed"),
    ] {
        let (_guard, root) = workspace();
        let hooks = otto_config::plugins::Hooks {
            before_tool: vec![shell_hook("true")],
            ..Default::default()
        };
        let executor = Arc::new(FailingExecutor {
            error: error.clone(),
        });
        let runtime = Runtime::new(
            &Default::default(),
            &root,
            &hooks,
            execution(&root, executor),
        )
        .unwrap();
        let result = runtime
            .bind(super::tests::binding(), None)
            .run(
                "before_tool",
                json!({"tool": "write"}),
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(result.unwrap_err(), expected, "{error:?}");
    }
}

#[tokio::test]
async fn a_failing_before_hook_stops_the_later_hooks_of_the_event() {
    for event in ["before_tool", "session_start"] {
        let (_guard, root) = workspace();
        let deny = shell_hook(
            "read input; printf '%s' '{\"decision\":\"deny\",\"reason\":\"later hook ran\"}'",
        );
        let mut hooks = otto_config::plugins::Hooks::default();
        let entries = vec![shell_hook("exit 1"), deny];
        match event {
            "before_tool" => hooks.before_tool = entries,
            _ => hooks.session_start = entries,
        }
        let result = standalone(&root, hooks)
            .bind(super::tests::binding(), None)
            .run(event, json!({"tool": "write"}), &CancellationToken::new())
            .await;
        assert_eq!(result.unwrap_err(), "plugin command failed", "{event}");
    }
}

/// A log sink whose bytes the test reads back.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn the_failure_log_line_redacts_known_secrets_and_the_error_does_not() {
    let (_guard, root) = workspace();
    let captured = Captured::default();
    let hooks = otto_config::plugins::Hooks {
        after_tool: vec![shell_hook("exit 1"), shell_hook("exit 2")],
        ..Default::default()
    };
    let mut execution = execution(&root, direct_executor(&root));
    execution.secrets = vec!["command".into()];
    execution.logger = Arc::new(otto_log::Logger::new(Box::new(captured.clone())));
    let runtime = Runtime::new(&Default::default(), &root, &hooks, execution).unwrap();
    let error = runtime
        .bind(super::tests::binding(), None)
        .run(
            "after_tool",
            json!({"content": "c"}),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(error, "plugin command failed; plugin command failed");
    let log = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(
        log.ends_with(
            " level=WARN msg=hook_failed event=after_tool \
             error=\"plugin [REDACTED] failed; plugin [REDACTED] failed\"\n"
        ),
        "{log}"
    );
}

const PLACEHOLDER_SCRIPT: &str = "read input; printf '{\"notice\":\"%s\"}' \"$1\"";
const PLACEHOLDERS: &str = "${PLUGIN_ROOT}|${CLAUDE_PLUGIN_ROOT}|${CODEX_PLUGIN_ROOT}";

fn placeholder_hooks() -> Value {
    json!({"version": 1, "hooks": {"before_prompt": [{
        "command": ["/bin/sh", "-c", PLACEHOLDER_SCRIPT, "sh", PLACEHOLDERS]
    }]}})
}

/// The notice of the `before_prompt` hook of the one installed, trusted package.
async fn placeholder_notice(fixture: &Fixture, name: &str) -> (String, PathBuf) {
    fixture.service().change(name, "trust").unwrap();
    let snapshot = Snapshot::load(
        fixture.home.path(),
        &otto_config::File::default(),
        &fixture.env(),
    );
    let root = fixture.service().package_path(&snapshot.packages[0].digest);
    let (_guard, workspace) = workspace();
    let runtime = Runtime::new(
        &snapshot,
        fixture.home.path(),
        &Default::default(),
        execution(&workspace, direct_executor(&workspace)),
    )
    .unwrap();
    let notice = runtime
        .bind(super::tests::binding(), None)
        .run("before_prompt", json!({}), &CancellationToken::new())
        .await
        .unwrap()
        .notice
        .unwrap();
    (notice, root)
}

#[tokio::test]
async fn host_specific_placeholders_expand_only_in_legacy_package_commands() {
    let fixture = Fixture::new();
    let path = fixture.package_with_extension("portable", placeholder_hooks());
    fixture.install(&path);
    let (notice, root) = placeholder_notice(&fixture, "portable").await;
    assert_eq!(
        notice,
        format!(
            "{}|${{CLAUDE_PLUGIN_ROOT}}|${{CODEX_PLUGIN_ROOT}}",
            root.display()
        )
    );

    let fixture = Fixture::new();
    let path = fixture.home.path().join("source-legacy");
    fs::create_dir_all(path.join(".claude-plugin")).unwrap();
    fs::write(
        path.join(".claude-plugin/plugin.json"),
        json!({"name": "legacy", "extensions": {"dev.otto": placeholder_hooks()}}).to_string(),
    )
    .unwrap();
    let installed = fixture.install(&path);
    assert_eq!(installed.package.format, "claude");
    let (notice, root) = placeholder_notice(&fixture, "legacy").await;
    let root = root.display();
    assert_eq!(notice, format!("{root}|{root}|{root}"));
}

const TOOL_SCRIPT: &str =
    "cat > tool-input.json; printf '%s' '{\"content\":\"recorded\",\"is_error\":true}'";

/// A trusted package `demo` with the custom tool `record`, which writes its stdin to
/// `tool-input.json` in the workspace and reports an error result.
fn record_tool(fixture: &Fixture, workspace: &Path) -> Box<dyn otto_tool::Tool + Send + Sync> {
    let path = fixture.package_with_extension(
        "demo",
        json!({"version": 1, "tools": [{
            "name": "record",
            "description": "Record the call",
            "input_schema": {"type": "object", "properties": {"value": {"type": "integer"}}},
            "command": ["/bin/sh", "-c", TOOL_SCRIPT]
        }]}),
    );
    fixture.install(&path);
    fixture.service().change("demo", "trust").unwrap();
    let snapshot = Snapshot::load(
        fixture.home.path(),
        &otto_config::File::default(),
        &fixture.env(),
    );
    let runtime = Runtime::new(
        &snapshot,
        fixture.home.path(),
        &Default::default(),
        execution(workspace, direct_executor(workspace)),
    )
    .unwrap();
    runtime.tools().remove(0)
}

fn recorded_input(workspace: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(workspace.join("tool-input.json")).unwrap()).unwrap()
}

fn approval(workspace: &str) -> otto_core::approval::Request {
    otto_core::approval::Request {
        options: Vec::new(),
        schema_version: 1,
        id: "approval-1".into(),
        revision: 1,
        kind: otto_core::approval::Kind::Authorization,
        authority: otto_core::approval::Authority::Bounded,
        scope: otto_core::approval::Scope {
            workspace: workspace.into(),
            session_id: "session-1".into(),
            task_id: "task-1".into(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: otto_core::approval::Subject {
            tool_call_id: "call-2".into(),
            source: "plugin".into(),
            id: "op_test".into(),
            version: "digest".into(),
            details: String::new(),
        },
        title: "Run plugin__demo__record".into(),
        reason: "Execute a plugin command in the current sandbox".into(),
        persistent: false,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state: otto_core::approval::State::Approved,
        decision: None,
        application: otto_core::approval::ApplicationState::Applying,
        application_error: String::new(),
        review: None,
    }
}

#[tokio::test]
async fn tool_calls_send_their_metadata_and_keep_the_reported_error_flag() {
    let fixture = Fixture::new();
    let (_guard, root) = workspace();
    let tool = record_tool(&fixture, &root);
    let arguments = serde_json::value::RawValue::from_string("{\"value\":3}".into()).unwrap();
    let operation_id: otto_core::model::OperationId = serde_json::from_str("\"op_test\"").unwrap();
    let call = |tool_call_id| otto_core::tool::ToolCall {
        tool_call_id,
        operation_id: &operation_id,
        name: "plugin__demo__record",
        arguments: &arguments,
        attempt: 2,
    };
    let expected = otto_core::tool::ToolResult {
        content: "recorded".into(),
        is_error: true,
        ..Default::default()
    };
    let payload = |metadata: Value| {
        json!({
            "version": 1,
            "event": "tool",
            "workspace": root,
            "tool": "plugin__demo__record",
            "arguments": {"value": 3},
            "metadata": metadata
        })
    };

    let result = tool
        .execute_call(call("call-1"), &CancellationToken::new())
        .await;
    assert_eq!(result, expected);
    assert_eq!(
        recorded_input(&root),
        payload(json!({"tool_call_id": "call-1", "operation_id": "op_test", "attempt": 2}))
    );

    let result = tool
        .execute_approved(
            call("call-2"),
            &CancellationToken::new(),
            &approval("/approved-workspace"),
        )
        .await;
    assert_eq!(result, expected);
    assert_eq!(
        recorded_input(&root),
        payload(json!({
            "tool_call_id": "call-2",
            "operation_id": "op_test",
            "attempt": 2,
            "session_id": "session-1",
            "task_id": "task-1",
            "workspace": "/approved-workspace"
        }))
    );
}
