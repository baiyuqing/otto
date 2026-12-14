use super::*;
use crate::{Service, Snapshot, package};
use otto_config::{File, plugins::MemoryCommand};
use otto_core::memory::{
    Content, Coverage, ErrorKind, MemoryContext, MemoryService, Origin, RecallRequest,
    RememberRequest, Scope,
};
use otto_sandbox::{Executor, FilesystemMode, NetworkMode, Policy, direct::DirectDriver};
use std::{collections::HashMap, fs};

const DESCRIBE_REPLY: &str = r#"{"result":{"identity":"fixture","version":1,"capabilities":[]}}"#;
const RECALL_REPLY: &str = r#"{"result":{"items":[],"used_tokens":3,"coverage":"complete"}}"#;

struct MemoryFixture {
    home: tempfile::TempDir,
    log: PathBuf,
}
impl Drop for MemoryFixture {
    fn drop(&mut self) {
        let _ = crate::thaw(self.home.path());
    }
}
impl MemoryFixture {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let log = home.path().join("memory.log");
        Self { home, log }
    }
    fn service(&self) -> Service {
        Service::new(self.home.path())
    }
    /// Installs package `name` with `components` as its `dev.otto` extension.
    fn install(&self, name: &str, components: Value, trust: bool) {
        let source = self.home.path().join(format!("source-{name}"));
        fs::create_dir_all(&source).unwrap();
        let manifest = json!({
            "$schema": package::PLUGIN_SCHEMA,
            "name": name,
            "extensions": {"dev.otto": components}
        });
        fs::write(source.join("plugin.json"), manifest.to_string()).unwrap();
        self.service()
            .install(source.to_str().unwrap(), None)
            .unwrap();
        if trust {
            self.service().change(name, "trust").unwrap();
        }
    }
    /// Installs and trusts a memory package whose command is the shell `body`, with a 1s timeout.
    fn install_memory(&self, name: &str, body: &str) {
        self.install(
            name,
            json!({"version":1,"memory":{"command":["/bin/sh","-c",body],"timeout":"1s"}}),
            true,
        );
    }
    /// A shell body that appends each stdin line to the log and answers by operation.
    fn script(&self, recall: &str, remember: &str) -> String {
        format!(
            "read line; printf '%s\\n' \"$line\" >> {log}\n\
             case \"$line\" in\n\
             *'\"operation\":\"describe\"'*) printf '%s' '{DESCRIBE_REPLY}';;\n\
             *'\"operation\":\"recall\"'*) {recall};;\n\
             *'\"operation\":\"remember\"'*) {remember};;\n\
             esac",
            log = self.log.display()
        )
    }
    fn log_lines(&self) -> Vec<Value> {
        fs::read_to_string(&self.log)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    fn snapshot(&self) -> Snapshot {
        let env = HashMap::from([
            (
                "HOME".into(),
                self.home.path().to_string_lossy().into_owned(),
            ),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ]);
        Snapshot::load(self.home.path(), &File::default(), &env)
    }
    fn runtime(&self, snapshot: &Snapshot) -> Arc<Runtime> {
        let workspace = fs::canonicalize(self.home.path()).unwrap();
        let executor = Executor::new(
            Arc::new(DirectDriver::new()),
            Policy {
                filesystem: FilesystemMode::Unconfined,
                network: NetworkMode::Allow,
            },
            &workspace,
        )
        .unwrap();
        Runtime::new(
            snapshot,
            self.home.path(),
            &Default::default(),
            Execution {
                executor: Some(Arc::new(executor)),
                environment: vec!["PATH=/usr/bin:/bin".into()],
                package_environment: Default::default(),
                workspace,
                guard: None,
                secrets: Vec::new(),
                logger: Arc::new(otto_log::Logger::discard()),
            },
        )
        .unwrap()
    }
    async fn source(&self, name: &str) -> Result<PluginMemoryService, String> {
        let snapshot = self.snapshot();
        self.runtime(&snapshot)
            .memory_source(&snapshot, name, &CancellationToken::new())
            .await
    }
}

fn memory_context() -> MemoryContext {
    MemoryContext {
        principal: "user/default".into(),
        scopes: vec![Scope {
            namespace: "user".into(),
            id: "default".into(),
        }],
        write_scope: None,
        workspace_id: None,
        session_id: None,
        task_id: None,
        origin: Origin::Human,
    }
}
fn recall_request() -> RecallRequest {
    RecallRequest {
        scope_filter: None,
        context: memory_context(),
        query: "database".into(),
        limit: 5,
        token_budget: 100,
    }
}
fn remember_request() -> RememberRequest {
    RememberRequest {
        key: None,
        context: memory_context(),
        request_id: "r1".into(),
        content: Content::Text("note".into()),
        target: None,
        metadata: Default::default(),
    }
}
fn kind<T: std::fmt::Debug>(result: otto_core::memory::Result<T>) -> ErrorKind {
    result.unwrap_err().kind
}

#[tokio::test]
async fn describe_then_recall_exchange_one_json_line_each() {
    let f = MemoryFixture::new();
    f.install_memory(
        "mem",
        &f.script(&format!("printf '%s' '{RECALL_REPLY}'"), "exit 1"),
    );
    let service = f.source("mem").await.unwrap();
    assert_eq!(service.describe().identity, "fixture");
    let request = recall_request();
    let result = service
        .recall(&request, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(result.coverage, Coverage::Complete);
    assert_eq!(result.used_tokens, Some(3));
    let lines = f.log_lines();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], json!({"version":1,"operation":"describe"}));
    assert_eq!(
        lines[1],
        json!({"version":1,"operation":"recall","request":serde_json::to_value(&request).unwrap()})
    );
}

#[tokio::test]
async fn plugin_error_kind_is_kept_and_its_text_is_discarded() {
    let f = MemoryFixture::new();
    let reply = r#"{"error":{"kind":"rate_limited"}}"#;
    f.install_memory(
        "mem",
        &f.script(&format!("printf '%s' '{reply}'"), "exit 1"),
    );
    let service = f.source("mem").await.unwrap();
    let error = service
        .recall(&recall_request(), &CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(error, otto_core::memory::Error::new(ErrorKind::RateLimited));

    // An error body with extra text, or a reply holding both keys, is not accepted.
    for reply in [
        r#"{"error":{"kind":"rate_limited","message":"secret"}}"#,
        r#"{"result":{"items":[],"used_tokens":null,"coverage":"complete"},"error":{"kind":"closed"}}"#,
        "not json",
    ] {
        let f = MemoryFixture::new();
        f.install_memory(
            "mem",
            &f.script(&format!("printf '%s' '{reply}'"), "exit 1"),
        );
        let service = f.source("mem").await.unwrap();
        let result = service
            .recall(&recall_request(), &CancellationToken::new())
            .await;
        assert_eq!(kind(result), ErrorKind::Unavailable, "{reply}");
    }
}

#[tokio::test]
async fn failing_and_mistyped_commands_are_unavailable() {
    let f = MemoryFixture::new();
    f.install_memory(
        "mem",
        &f.script("exit 1", r#"printf '%s' '{"result":{"wrong":1}}'"#),
    );
    let service = f.source("mem").await.unwrap();
    let token = CancellationToken::new();
    assert_eq!(
        kind(service.recall(&recall_request(), &token).await),
        ErrorKind::Unavailable
    );
    assert_eq!(
        kind(service.remember(&remember_request(), &token).await),
        ErrorKind::Unavailable
    );
}

#[tokio::test]
async fn a_timeout_is_unknown_for_effects_and_unavailable_for_reads() {
    let f = MemoryFixture::new();
    let capability = otto_core::memory::Capability::new(otto_core::memory::Operation::Recall);
    let describe =
        json!({"result": {"identity": "fixture", "version": 1, "capabilities": [capability]}});
    let script = f
        .script("sleep 5", "sleep 5")
        .replace(DESCRIBE_REPLY, &describe.to_string());
    f.install_memory("mem", &script);
    let service = f.source("mem").await.unwrap();
    let token = CancellationToken::new();
    assert_eq!(
        kind(service.remember(&remember_request(), &token).await),
        ErrorKind::OutcomeUnknown
    );
    let grant = otto_core::memory::LearningGrant {
        scopes: memory_context().scopes,
        input_classes: vec!["explicit_memory".into()],
        background: false,
    };
    let client = otto_memory::client::Client::new(Arc::new(service), grant).expect("valid plugin");
    for reason in [
        otto_core::memory::ErrorDiagnostic::Timeout,
        otto_core::memory::ErrorDiagnostic::Cancelled,
    ] {
        let request = recall_request();
        let result = client.recall(&request, &token);
        let result = if reason == otto_core::memory::ErrorDiagnostic::Cancelled {
            let before = f.log_lines().len();
            let cancel_after_dispatch = async {
                while f.log_lines().len() == before {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                token.cancel();
            };
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                tokio::join!(result, cancel_after_dispatch).0
            })
            .await
            .expect("recall dispatched")
        } else {
            result.await
        };
        let error = result.expect_err("read fails safely");
        assert_eq!(error.kind, ErrorKind::Unavailable);
        assert_eq!(error.diagnostic, Some(reason));
    }
}

#[tokio::test]
async fn unusable_packages_give_distinct_reasons() {
    let f = MemoryFixture::new();
    f.install(
        "untrusted",
        json!({"version":1,"memory":{"command":["/bin/true"]}}),
        false,
    );
    f.install(
        "hooks-only",
        json!({"version":1,"tools":[{
            "name":"t","description":"d","input_schema":{"type":"object"},"command":["/bin/true"]
        }]}),
        true,
    );
    let fixture = &f;
    let reason = |name: &'static str| async move { fixture.source(name).await.err().unwrap() };
    assert_eq!(
        reason("untrusted").await,
        "memory plugin \"untrusted\" is not trusted; run otto plugin trust untrusted"
    );
    assert_eq!(
        reason("missing").await,
        "memory plugin \"missing\" is not installed or is disabled"
    );
    assert_eq!(
        reason("hooks-only").await,
        "memory plugin \"hooks-only\" declares no memory component"
    );
}

#[tokio::test]
async fn a_failing_describe_is_reported_with_the_package_name() {
    let f = MemoryFixture::new();
    f.install_memory("mem", "exit 1");
    let reason = f.source("mem").await.err().unwrap();
    assert_eq!(
        reason,
        "memory plugin \"mem\" describe failed: memory service unavailable"
    );
}

#[tokio::test]
async fn revoking_trust_makes_the_next_call_unavailable() {
    let f = MemoryFixture::new();
    f.install_memory(
        "mem",
        &f.script(&format!("printf '%s' '{RECALL_REPLY}'"), "exit 1"),
    );
    let service = f.source("mem").await.unwrap();
    let token = CancellationToken::new();
    service.recall(&recall_request(), &token).await.unwrap();
    f.service().change("mem", "revoke").unwrap();
    assert_eq!(
        kind(service.recall(&recall_request(), &token).await),
        ErrorKind::Unavailable
    );
    assert_eq!(f.log_lines().len(), 2);
}

#[test]
fn memory_component_validation_requires_a_runnable_command() {
    let memory = |command: Vec<String>, timeout: &str| Components {
        version: 1,
        memory: Some(MemoryCommand {
            command,
            timeout: timeout.into(),
        }),
        ..Default::default()
    };
    assert!(validate_components("m", &memory(vec![], "")).is_err());
    assert!(validate_components("m", &memory(vec!["run".into()], "301s")).is_err());
    assert!(validate_components("m", &memory(vec!["run".into()], "5s")).is_ok());
}

#[tokio::test]
async fn lifecycle_is_forwarded_as_a_read_operation_with_its_request() {
    let reply = r#"{"result":{"items":[{"id":"a","state":"superseded","revision":"2","replacement_id":"b"}]}}"#;
    let f = MemoryFixture::new();
    let body = format!(
        "read line; printf '%s\\n' \"$line\" >> {log}\n\
         case \"$line\" in\n\
         *'\"operation\":\"describe\"'*) printf '%s' '{DESCRIBE_REPLY}';;\n\
         *'\"operation\":\"lifecycle\"'*) printf '%s' '{reply}';;\n\
         esac",
        log = f.log.display()
    );
    f.install_memory("mem", &body);
    let service = f.source("mem").await.unwrap();
    let request = otto_core::memory::LifecycleRequest {
        context: memory_context(),
        ids: vec!["a".into(), "c".into()],
    };
    let result = service
        .lifecycle(&request, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        result.items,
        vec![otto_core::memory::LifecycleItem {
            id: "a".into(),
            state: otto_core::memory::LifecycleState::Superseded,
            revision: Some("2".into()),
            replacement_id: Some("b".into()),
        }]
    );
    assert_eq!(
        f.log_lines()[1],
        json!({"version":1,"operation":"lifecycle","request":serde_json::to_value(&request).unwrap()})
    );
}

/// Records each request and answers `describe` with a description and every
/// other operation with `closed`.
#[derive(Default)]
struct RecordingExecutor {
    requests: std::sync::Mutex<Vec<otto_sandbox::Request>>,
}
#[async_trait::async_trait]
impl otto_sandbox::CommandExecutor for RecordingExecutor {
    async fn execute(
        &self,
        request: otto_sandbox::Request,
        streams: otto_sandbox::Streams<'_>,
        _cancel: &CancellationToken,
    ) -> (otto_sandbox::ExitStatus, Result<(), otto_sandbox::Error>) {
        let input = String::from_utf8_lossy(request.stdin.as_deref().unwrap_or_default());
        let reply = if input.contains("\"operation\":\"describe\"") {
            DESCRIBE_REPLY
        } else {
            r#"{"error":{"kind":"closed"}}"#
        };
        streams.stdout.write_all(reply.as_bytes()).unwrap();
        self.requests.lock().unwrap().push(request);
        (otto_sandbox::ExitStatus::default(), Ok(()))
    }
}

impl MemoryFixture {
    /// A runtime whose commands go to `executor` and whose workspace is `workspace`.
    fn recording_runtime(
        &self,
        snapshot: &Snapshot,
        executor: Arc<RecordingExecutor>,
        workspace: PathBuf,
    ) -> Arc<Runtime> {
        Runtime::new(
            snapshot,
            self.home.path(),
            &Default::default(),
            Execution {
                executor: Some(executor),
                environment: vec!["PATH=/usr/bin:/bin".into()],
                package_environment: Default::default(),
                workspace,
                guard: None,
                secrets: Vec::new(),
                logger: Arc::new(otto_log::Logger::discard()),
            },
        )
        .unwrap()
    }
}

fn workspace_remember(namespace: &str) -> RememberRequest {
    let mut request = remember_request();
    request.context.write_scope = Some(Scope {
        namespace: namespace.into(),
        id: "id".into(),
    });
    request
}

#[tokio::test]
async fn only_the_memory_command_carries_the_user_memory_directory_grant() {
    let f = MemoryFixture::new();
    f.install_memory("mem", "exit 0");
    let snapshot = f.snapshot();
    let executor = Arc::new(RecordingExecutor::default());
    let workspace = fs::canonicalize(f.home.path()).unwrap();
    let runtime = f.recording_runtime(&snapshot, executor.clone(), workspace.clone());
    let token = CancellationToken::new();
    let service = runtime
        .memory_source(&snapshot, "mem", &token)
        .await
        .unwrap();
    service.recall(&recall_request(), &token).await.unwrap_err();

    // A hook or tool command of the same package goes through `command`.
    let package = runtime.packages[0].clone();
    let command = vec!["/bin/true".to_string()];
    let _ = runtime
        .command(
            Handler {
                command: &command,
                timeout: "1s",
            },
            Some(&package),
            json!({"event": "tool"}),
            &token,
            None,
        )
        .await;

    let expected = otto_sandbox::WriteScope::WorkspaceAnd(workspace.join(".otto/memory"));
    let scopes: Vec<_> = executor
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|request| request.write_scope.clone())
        .collect();
    assert_eq!(
        scopes,
        vec![
            expected.clone(),
            expected,
            otto_sandbox::WriteScope::Workspace
        ]
    );
}

#[tokio::test]
async fn a_workspace_remember_creates_the_workspace_memory_directory_only_then() {
    let f = MemoryFixture::new();
    f.install_memory("mem", "exit 0");
    let snapshot = f.snapshot();
    let workspace_dir = tempfile::tempdir().unwrap();
    let workspace = fs::canonicalize(workspace_dir.path()).unwrap();
    let runtime = f.recording_runtime(
        &snapshot,
        Arc::new(RecordingExecutor::default()),
        workspace.clone(),
    );
    let token = CancellationToken::new();
    let service = runtime
        .memory_source(&snapshot, "mem", &token)
        .await
        .unwrap();

    let _ = service.recall(&recall_request(), &token).await;
    let _ = service.remember(&workspace_remember("user"), &token).await;
    let _ = service.remember(&remember_request(), &token).await;
    assert!(
        !workspace.join(".otto").exists(),
        "created outside a workspace remember"
    );

    let _ = service
        .remember(&workspace_remember("workspace"), &token)
        .await;
    assert!(workspace.join(".otto/memory").is_dir());
}

#[tokio::test]
async fn a_symlinked_workspace_dot_otto_rejects_a_workspace_remember() {
    let f = MemoryFixture::new();
    f.install_memory("mem", "exit 0");
    let snapshot = f.snapshot();
    let workspace_dir = tempfile::tempdir().unwrap();
    let workspace = fs::canonicalize(workspace_dir.path()).unwrap();
    let target = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(target.path(), workspace.join(".otto")).unwrap();
    let executor = Arc::new(RecordingExecutor::default());
    let runtime = f.recording_runtime(&snapshot, executor.clone(), workspace);
    let token = CancellationToken::new();
    let service = runtime
        .memory_source(&snapshot, "mem", &token)
        .await
        .unwrap();
    let before = executor.requests.lock().unwrap().len();

    assert_eq!(
        kind(
            service
                .remember(&workspace_remember("workspace"), &token)
                .await
        ),
        ErrorKind::Rejected
    );
    assert!(!target.path().join("memory").exists());
    assert_eq!(
        executor.requests.lock().unwrap().len(),
        before,
        "the plugin command must not run"
    );
}

#[tokio::test]
async fn a_symlinked_user_memory_directory_fails_the_source() {
    let f = MemoryFixture::new();
    f.install_memory("mem", "exit 0");
    let target = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(target.path(), f.home.path().join(".otto/memory")).unwrap();
    assert_eq!(
        f.source("mem").await.err().unwrap(),
        "memory plugin \"mem\" cannot start: ~/.otto or ~/.otto/memory is a symbolic link or not a directory"
    );
}
