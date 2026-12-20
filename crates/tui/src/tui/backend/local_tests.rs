//! Local-controller requests: the status scope check, unresolved input ids,
//! agent detail transcripts, memory command errors and `/thinking` without a
//! save.

use std::sync::atomic::{AtomicUsize, Ordering};

use otto_assembly::builder::{Runner, SharedSession};
use otto_core::model::{Block, FinishReason, InputDelivery, Role};
use otto_core::operation::OperationControl;
use otto_core::provider::{
    Provider, ProviderSettlement, Request as ProviderRequest, Response as ProviderResponse,
    StreamSink,
};
use otto_subagent::record::{Recorder, TaskContext, TaskReader, TaskRepository};
use tokio::sync::Notify;

use super::*;

/// The bound on every wait for a spawned turn.
const WAIT: Duration = Duration::from_secs(10);

/// Holds its first call until `release` is notified; every call answers `done`.
#[derive(Default)]
struct Held {
    calls: AtomicUsize,
    started: Notify,
    release: Notify,
}

#[async_trait::async_trait]
impl Provider for Held {
    async fn complete(
        &self,
        _: &ProviderRequest,
        _: StreamSink<'_>,
        _: &dyn OperationControl,
    ) -> ProviderSettlement {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            self.started.notify_one();
            self.release.notified().await;
        }
        ProviderSettlement::succeeded(
            ProviderResponse {
                message: Message {
                    role: Role::Assistant,
                    blocks: vec![Block::text("done")],
                    finish_reason: Some(FinishReason::Stop),
                    ..Message::default()
                },
                ..ProviderResponse::default()
            },
            1,
        )
    }
}

/// Returns `row` for every lookup and records nothing.
struct OneTask {
    row: TaskRow,
}

impl Recorder for OneTask {
    fn upsert(&self, _: &TaskContext, _: &otto_subagent::tasks::Task) {}
}

impl TaskReader for OneTask {
    fn list(&self, _: &ListQuery) -> otto_subagent::record::Result<ListResult> {
        Ok(ListResult::default())
    }

    fn get(&self, _: &str, _: &str) -> otto_subagent::record::Result<Option<TaskRow>> {
        Ok(Some(self.row.clone()))
    }
}

impl TaskRepository for OneTask {}

struct Fixture {
    controller: Arc<Controller>,
    provider: Arc<Held>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

/// A controller with a held scripted provider. `session` replaces the
/// builder's session, `tasks` becomes the task repository, and
/// `dynamic_content` is passed to the controller.
fn fixture(
    session: Option<SharedSession>,
    tasks: Option<TaskRow>,
    dynamic_content: bool,
) -> Fixture {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let mut builder = otto_assembly::fixtures::builder(workspace.path(), sessions.path());
    if let Some(row) = tasks {
        Arc::get_mut(&mut builder.shared)
            .expect("the fixture builder holds the only reference to its shared state")
            .task_recorder = Some(Arc::new(OneTask { row }));
    }
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let session = session.unwrap_or_else(|| builder.create_session(&runtime).expect("session"));
    let info = builder.runtime_info(&runtime);
    let provider = Arc::new(Held::default());
    let runner = Runner::scripted(
        session.clone(),
        Arc::clone(&provider) as Arc<dyn Provider + Send + Sync>,
        Arc::new(otto_subagent::tasks::Tasks::new()),
    );
    Fixture {
        controller: Arc::new(Controller::new(
            builder,
            dynamic_content,
            session,
            runner,
            info,
        )),
        provider,
        _dirs: (workspace, sessions),
    }
}

fn ticket_for(controller: &Controller) -> Ticket {
    let info = controller.info();
    Ticket {
        workspace: info.workspace,
        session: info.session_id,
        surface: 1,
        generation: 1,
    }
}

/// With dynamic content off, `info` is empty and matches an empty ticket; the
/// header check alone then rejects a session whose id differs from the ticket
/// while its workspace matches.
#[tokio::test]
async fn a_status_read_is_rejected_when_only_the_session_id_differs() {
    let empty = Ticket {
        workspace: String::new(),
        session: String::new(),
        surface: 1,
        generation: 1,
    };
    let other_id = fixture(
        Some(SharedSession::memory(otto_assembly::fixtures::header(
            "status-session",
            "",
        ))),
        None,
        false,
    );
    let result = local(other_id.controller.clone(), &empty, Request::LocalStatus).await;
    assert_eq!(
        result.err().as_deref(),
        Some("session changed; status was not applied")
    );

    let same = fixture(
        Some(SharedSession::memory(otto_assembly::fixtures::header(
            "", "",
        ))),
        None,
        false,
    );
    let result = local(same.controller.clone(), &empty, Request::LocalStatus).await;
    assert!(matches!(result, Ok(Reply::LocalStatus(_))));
}

/// An input whose guidance was withdrawn is resolved; one whose guidance is
/// still queued for the run is reported.
#[tokio::test]
async fn local_status_reports_queued_guidance_but_not_withdrawn_guidance() {
    let fixture = fixture(None, None, true);
    let controller = &fixture.controller;
    let active = Arc::clone(controller);
    let turn = tokio::spawn(async move {
        active
            .prompt("original task", &mut |_| {}, &CancellationToken::new())
            .await
    });
    tokio::time::timeout(WAIT, fixture.provider.started.notified())
        .await
        .expect("the first provider call starts");

    let withdrawn = controller
        .prepare_input("first guidance", InputDelivery::Steering)
        .expect("first submission");
    let queued = controller
        .prepare_input("second guidance", InputDelivery::Steering)
        .expect("second submission");
    let message = controller
        .steer_input_with_provenance("first guidance", Some(&withdrawn.id), None)
        .expect("first guidance");
    controller
        .withdraw_steering(message.id)
        .expect("withdraw the first guidance");
    controller
        .steer_input_with_provenance("second guidance", Some(&queued.id), None)
        .expect("second guidance");

    let status = local_status(controller);
    assert_eq!(
        status.unresolved_input_ids,
        std::slice::from_ref(&queued.id)
    );

    fixture.provider.release.notify_one();
    tokio::time::timeout(WAIT, turn)
        .await
        .expect("the turn ends")
        .expect("the turn task")
        .expect("the turn");
}

/// A task row with a session path returns the child transcript; one without a
/// path is reported as missing.
#[tokio::test]
async fn agent_detail_reads_the_child_transcript_from_the_session_path() {
    let children = tempfile::tempdir().expect("children");
    let child_workspace = tempfile::tempdir().expect("child workspace");
    let store = otto_session::Store::create(
        children.path(),
        otto_assembly::fixtures::header("child-session", child_workspace.path()),
    )
    .expect("child session");
    let prompt = Message {
        role: Role::User,
        blocks: vec![Block::text("summarize the report")],
        created_at: chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("fixed time"),
        ..Message::default()
    };
    store.append_message(&prompt).expect("append");
    let path = store.path();
    drop(store);

    let row = TaskRow {
        parent_session: "parent".into(),
        task_id: "t1".into(),
        session_path: path,
        ..TaskRow::default()
    };
    let fixture = fixture(None, Some(row.clone()), true);
    let ticket = ticket_for(&fixture.controller);
    let request = Request::AgentDetail {
        parent: "parent".into(),
        id: "t1".into(),
    };
    let Ok(Reply::AgentDetail {
        row: read,
        history,
        missing,
    }) = local(fixture.controller.clone(), &ticket, request).await
    else {
        panic!("agent detail reply");
    };
    assert_eq!(read, row);
    assert!(!missing);
    let texts: Vec<_> = history
        .iter()
        .map(|message| (message.role.clone(), message.text()))
        .collect();
    assert_eq!(texts, [(Role::User, "summarize the report".to_string())]);

    let without_path = fixture_without_path();
    let ticket = ticket_for(&without_path.controller);
    let request = Request::AgentDetail {
        parent: "parent".into(),
        id: "t2".into(),
    };
    let Ok(Reply::AgentDetail {
        history, missing, ..
    }) = local(without_path.controller.clone(), &ticket, request).await
    else {
        panic!("agent detail reply");
    };
    assert!(missing);
    assert!(history.is_empty());
}

fn fixture_without_path() -> Fixture {
    let row = TaskRow {
        parent_session: "parent".into(),
        task_id: "t2".into(),
        ..TaskRow::default()
    };
    fixture(None, Some(row), true)
}

/// A memory command refused as invalid is shown by the controller's own
/// receipt; the backend reply carries no message of its own.
#[tokio::test]
async fn a_memory_command_refused_as_invalid_replies_with_an_empty_message() {
    let fixture = fixture(None, None, true);
    let reply = local_command(
        fixture.controller.clone(),
        Command::MemoryInvocation {
            name: "forget".into(),
            args: String::new(),
        },
    )
    .await;
    let Ok(Reply::Operation {
        message,
        history,
        prompt,
        ..
    }) = reply
    else {
        panic!("memory command reply");
    };
    assert_eq!(message, "");
    assert!(history.is_some());
    assert!(prompt.is_none());
}

/// `/thinking high` without a save reports the applied level and nothing else.
#[tokio::test]
async fn thinking_without_a_save_reports_only_the_applied_level() {
    let fixture = fixture(None, None, true);
    let reply = local_command(
        fixture.controller.clone(),
        Command::SetThinking {
            thinking: "high".into(),
            save: false,
        },
    )
    .await;
    let Ok(Reply::Operation { message, info, .. }) = reply else {
        panic!("thinking reply");
    };
    assert_eq!(message, "Thinking: high");
    assert_eq!(info.thinking, "high");
}
