use super::*;
use otto_runtime::fixtures;
use otto_runtime::subagent::tasks::{Task, TaskStatus};
use tokio_util::sync::CancellationToken;
mod mcp_commands;
mod task_commands;

#[derive(Clone, Default)]
struct Buffer(Arc<std::sync::Mutex<Vec<u8>>>);

impl Buffer {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().expect("buffer").clone()).expect("utf-8")
    }
}

impl std::io::Write for Buffer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("buffer").extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Feeds `input` to a REPL on `controller` and returns its two streams.
async fn session(input: &str, controller: &Controller) -> (String, String) {
    let stdout = Buffer::default();
    let stderr = Buffer::default();
    let mut repl = Repl::new(
        controller,
        Box::new(stdout.clone()),
        Box::new(stderr.clone()),
    );
    repl.run(
        std::io::Cursor::new(input.as_bytes().to_vec()),
        &CancellationToken::new(),
    )
    .await
    .expect("run");
    (stdout.text(), stderr.text())
}

#[tokio::test]
async fn the_help_text_lists_the_remember_and_task_commands() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = fixtures::controller(workspace.path(), sessions.path()).await;

    let (stdout, _) = session("/help\n/exit\n", &controller).await;

    for command in ["/remember", "/agents", "/mcp"] {
        assert!(stdout.contains(command), "{command} missing from {stdout}");
    }
    for command in ["/memory list", "/memory review"] {
        assert!(!stdout.contains(command), "{command} listed in {stdout}");
    }
    assert!(
        stdout
            .lines()
            .any(|line| line.trim() == "/task     list sub-agent tasks"),
        "bare /task usage missing from {stdout}"
    );
}

#[tokio::test]
async fn remember_without_a_service_is_a_command_error() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = fixtures::controller(workspace.path(), sessions.path()).await;

    let mut repl = Repl::new(
        &controller,
        Box::new(Buffer::default()),
        Box::new(Buffer::default()),
    );
    let error = repl
        .run(
            std::io::Cursor::new(b"/remember prefers dark mode\n".to_vec()),
            &CancellationToken::new(),
        )
        .await
        .expect_err("command error");
    assert!(
        super::super::repl::is_command_error(&error, "/remember"),
        "{error:?}"
    );
    assert_eq!(error.to_string(), "memory is not available");
}

#[tokio::test(flavor = "multi_thread")]
async fn remember_reaches_the_injected_memory_service() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = fixtures::controller_with_memory_service(
        workspace.path(),
        sessions.path(),
        Arc::new(AcceptingMemory),
    )
    .await;

    let (stdout, stderr) = session(
        "/remember --scope bogus text\n/remember --kind preference --key editor vim\n/exit\n",
        &controller,
    )
    .await;

    assert!(
        stderr.contains("unknown scope \"bogus\", want user or workspace"),
        "{stderr}"
    );
    assert!(stdout.contains("remembered item-1"), "{stdout}");
}

/// A memory service that applies every `remember` request.
struct AcceptingMemory;

#[async_trait::async_trait]
impl otto_core::memory::MemoryService for AcceptingMemory {
    fn describe(&self) -> otto_core::memory::ServiceDescription {
        use otto_core::memory::{Capability, Effect, Operation};
        let mut description = otto_core::memory::ServiceDescription::new("accepting".into());
        description
            .capabilities
            .push(Capability::new(Operation::Recall));
        let mut remember = Capability::new(Operation::Remember);
        remember.supports_reviewed_changes = true;
        remember.effects = vec![Effect::ChangeMemory];
        description.capabilities.push(remember);
        description
    }

    async fn recall(
        &self,
        _: &otto_core::memory::RecallRequest,
        _: &dyn otto_core::operation::OperationControl,
    ) -> otto_core::memory::Result<otto_core::memory::RecallResult> {
        Err(otto_core::memory::Error::new(
            otto_core::memory::ErrorKind::Unsupported,
        ))
    }

    async fn remember(
        &self,
        request: &otto_core::memory::RememberRequest,
        _: &dyn otto_core::operation::OperationControl,
    ) -> otto_core::memory::Result<otto_core::memory::Receipt> {
        use otto_core::memory as port;
        Ok(port::Receipt {
            request_id: request.request_id.clone(),
            operation_ref: None,
            admission: port::Admission::Acknowledged,
            completion: port::Completion::Complete,
            visibility: port::Visibility::Unknown,
            items: vec![port::ItemOutcome {
                reference: Some(port::MemoryRef {
                    organization_id: request.context.organization_id.clone(),
                    service: "accepting".into(),
                    scope: request.context.write_scope.clone().unwrap(),
                    id: "item-1".into(),
                    revision: None,
                }),
                state: port::ItemState::Applied,
                reason: None,
            }],
            forget_coverage: None,
        })
    }
}
