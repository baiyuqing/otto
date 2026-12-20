//! The restricted approval dialogue: input validation, the notifications it
//! leaves for the session runner, cancellation, and `approval_withdrawn`.

use super::*;
use otto_core::inbox::Notification;
use otto_core::model::{FinishReason, InputProvenance, InputSource, Role};
use otto_core::operation::OperationControl;
use otto_core::provider::{Provider, ProviderSettlement, Request, Response, StreamSink};
use std::sync::atomic::{AtomicUsize, Ordering};

const LENGTH_ERROR: &str = "approval message must contain 1 to 32000 bytes";

/// Answers every dialogue request with the text `handled`, or fails. With
/// `cancel`, it cancels that token first, as a user cancelling mid-request.
struct Answer {
    fail: bool,
    cancel: Option<CancellationToken>,
    calls: AtomicUsize,
}

impl Answer {
    fn new(fail: bool, cancel: Option<CancellationToken>) -> Arc<Self> {
        Arc::new(Self {
            fail,
            cancel,
            calls: AtomicUsize::new(0),
        })
    }
}

#[async_trait::async_trait]
impl Provider for Answer {
    async fn complete(
        &self,
        _: &Request,
        _: StreamSink<'_>,
        _: &dyn OperationControl,
    ) -> ProviderSettlement {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
        if self.fail {
            return ProviderSettlement::failed(
                otto_core::provider::ProviderError::Other("fixture failure".into()),
                1,
                otto_core::model::EffectCertainty::NotStarted,
            );
        }
        ProviderSettlement::succeeded(
            Response {
                message: Message {
                    role: Role::Assistant,
                    blocks: vec![Block::text("handled")],
                    finish_reason: Some(FinishReason::Stop),
                    ..Message::default()
                },
                ..Response::default()
            },
            1,
        )
    }
}

/// A controller whose scripted runner uses `provider`, with one pending
/// elevated-command request. Returns the controller, the approvals and the
/// request id.
async fn bash_dialogue(
    workspace: &Path,
    sessions: &Path,
    provider: Arc<Answer>,
) -> (
    Controller,
    Arc<otto_shell_tool::bash::BashApprovals>,
    String,
) {
    let (_, approvals, _) = controller_with_approvals(workspace, sessions).await;
    let mut builder = builder(workspace, sessions);
    builder.bash_approvals = Some(Arc::clone(&approvals));
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let id = approvals.request(&session.header().id, "fixture command");
    let runner = Runner::scripted(
        session.clone(),
        provider,
        Arc::new(otto_subagent::tasks::Tasks::new()),
    );
    let info = builder.runtime_info(&runtime);
    let controller = Controller::new(builder, true, session, runner, info);
    (controller, approvals, id)
}

/// A controller whose scripted runner uses `provider`, with one pending,
/// blocking request in the shared approval service. Returns its id.
async fn shared_dialogue(
    workspace: &Path,
    sessions: &Path,
    provider: Arc<Answer>,
) -> (Controller, String) {
    let builder = builder(workspace, sessions);
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let runner = Runner::scripted(
        session.clone(),
        provider,
        Arc::new(otto_subagent::tasks::Tasks::new()),
    );
    let info = builder.runtime_info(&runtime);
    let controller = Controller::new(builder, true, session, runner, info);
    let scope = controller.approval_scope();
    let service = controller.approval_service().clone();
    service
        .set_mode(&scope, otto_core::approval::ApprovalMode::Manual)
        .expect("manual mode");
    let request = service
        .create(otto_approval::Proposal {
            kind: otto_core::approval::Kind::Authorization,
            authority: otto_core::approval::Authority::Boundary,
            scope,
            subject: otto_core::approval::Subject {
                tool_call_id: "call".into(),
                source: "mcp".into(),
                id: "prepared".into(),
                version: "v1".into(),
                details: "exact prepared call".into(),
            },
            title: "Prepared effect".into(),
            reason: "User choice".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .expect("request");
    (controller, request.id)
}

async fn ask(
    controller: &Controller,
    text: &str,
    input_id: Option<&str>,
    provenance: Option<InputProvenance>,
) -> Result<Option<approval_control::ControlReply>, String> {
    controller
        .approval_message_with_provenance(
            text,
            None,
            input_id,
            provenance,
            &CancellationToken::new(),
        )
        .await
}

fn queued(controller: &Controller) -> Vec<Notification> {
    controller
        .runner()
        .expect("runner")
        .mailbox()
        .queued()
        .into_iter()
        .map(|entry| entry.notification)
        .collect()
}

fn user_message(text: &str, id: &str, provenance: Option<InputProvenance>) -> Notification {
    Notification {
        kind: Some(NotificationKind::UserMessage),
        text: text.to_string(),
        id: id.to_string(),
        input_provenance: provenance,
        ..Notification::default()
    }
}

#[tokio::test]
async fn an_invalid_input_id_is_refused_before_any_approval_lookup() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;

    for id in ["", "has space", "slash/inside"] {
        assert_eq!(
            ask(&controller, "hello", Some(id), None).await.unwrap_err(),
            "invalid input_id",
            "{id:?}"
        );
    }
    assert!(
        ask(&controller, "hello", Some("valid-id_1.2:3"), None)
            .await
            .expect("no pending approval")
            .is_none()
    );
}

#[tokio::test]
async fn the_bash_dialogue_accepts_1_to_32000_bytes() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = Answer::new(false, None);
    let (controller, _, _) =
        bash_dialogue(workspace.path(), sessions.path(), Arc::clone(&provider)).await;

    for text in ["", "   \n\t", &"a".repeat(32_001)] {
        assert_eq!(
            ask(&controller, text, None, None).await.unwrap_err(),
            LENGTH_ERROR,
            "{} bytes",
            text.len()
        );
    }
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    let longest = "a".repeat(32_000);
    let reply = ask(&controller, &longest, Some("bash-longest"), None)
        .await
        .expect("dialogue")
        .expect("reply");
    assert_eq!(reply.text, "handled");
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_finished_bash_dialogue_queues_the_user_message_and_the_answer() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let (controller, _, id) =
        bash_dialogue(workspace.path(), sessions.path(), Answer::new(false, None)).await;

    let reply = ask(&controller, "what does it run?", Some("bash-input-1"), None)
        .await
        .expect("dialogue")
        .expect("reply");

    assert_eq!(reply.text, "handled");
    assert!(!reply.queued);
    assert_eq!(reply.input_id.as_deref(), Some("bash-input-1"));
    let queued = queued(&controller);
    assert_eq!(queued.len(), 2, "{queued:?}");
    assert_eq!(
        queued[0],
        user_message(
            &format!("Regarding pending approval {id}:\nwhat does it run?"),
            "bash-input-1",
            None
        )
    );
    assert_eq!(queued[1].kind, None);
    assert_eq!(
        queued[1].text,
        format!("Approval dialogue for {id}: handled")
    );
}

#[tokio::test]
async fn a_failed_bash_dialogue_queues_the_raw_user_message_with_its_provenance() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let (controller, _, id) =
        bash_dialogue(workspace.path(), sessions.path(), Answer::new(true, None)).await;
    let provenance = InputProvenance::local(InputSource::Tui);

    let reply = ask(
        &controller,
        "what does it run?",
        Some("bash-input-2"),
        Some(provenance),
    )
    .await
    .expect("dialogue")
    .expect("reply");

    assert!(
        reply
            .text
            .starts_with("The approval dialogue did not finish: "),
        "{}",
        reply.text
    );
    assert!(
        reply
            .text
            .ends_with("\nThe captured approval request is still pending."),
        "{}",
        reply.text
    );
    assert!(!reply.queued);
    assert_eq!(reply.input_id.as_deref(), Some("bash-input-2"));
    let queued = queued(&controller);
    assert_eq!(queued.len(), 2, "{queued:?}");
    assert_eq!(
        queued[0],
        user_message("what does it run?", "bash-input-2", Some(provenance))
    );
    assert_eq!(queued[1].kind, None);
    assert_eq!(queued[1].input_provenance, None);
    assert_eq!(
        queued[1].text,
        format!("Approval dialogue for {id} ended early: {}", reply.text)
    );
}

#[tokio::test]
async fn a_bash_dialogue_cancelled_during_the_request_reports_context_canceled() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let cancel = CancellationToken::new();
    let (controller, approvals, id) = bash_dialogue(
        workspace.path(),
        sessions.path(),
        Answer::new(true, Some(cancel.clone())),
    )
    .await;

    let result = controller
        .approval_message_with_provenance("explain", None, None, None, &cancel)
        .await;

    assert_eq!(result.unwrap_err(), "context canceled");
    assert!(queued(&controller).is_empty());
    let session_id = controller.info().session_id;
    assert_eq!(
        approvals.pending_command(&session_id, &id).as_deref(),
        Some("fixture command")
    );
}

#[tokio::test]
async fn the_shared_dialogue_accepts_1_to_32000_bytes() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = Answer::new(false, None);
    let (controller, _) =
        shared_dialogue(workspace.path(), sessions.path(), Arc::clone(&provider)).await;

    for text in ["", "   \n\t", &"a".repeat(32_001)] {
        assert_eq!(
            ask(&controller, text, None, None).await.unwrap_err(),
            LENGTH_ERROR,
            "{} bytes",
            text.len()
        );
    }
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
    let longest = "a".repeat(32_000);
    let reply = ask(&controller, &longest, Some("shared-longest"), None)
        .await
        .expect("dialogue")
        .expect("reply");
    assert_eq!(reply.text, "handled");
    assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_shared_dialogue_queues_the_user_message_and_the_answer() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let (controller, id) =
        shared_dialogue(workspace.path(), sessions.path(), Answer::new(false, None)).await;

    let reply = ask(&controller, "explain it", Some("shared-input-1"), None)
        .await
        .expect("dialogue")
        .expect("reply");

    assert_eq!(reply.text, "handled");
    assert!(!reply.queued);
    assert_eq!(reply.input_id.as_deref(), Some("shared-input-1"));
    let queued = queued(&controller);
    assert_eq!(queued.len(), 2, "{queued:?}");
    assert_eq!(
        queued[0],
        user_message(
            &format!("Regarding approval {id}: explain it"),
            "shared-input-1",
            None
        )
    );
    assert_eq!(queued[1].kind, None);
    assert_eq!(queued[1].text, "Approval dialogue: handled");
}

#[tokio::test]
async fn a_shared_dialogue_with_provenance_queues_the_raw_user_message() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let (controller, _) =
        shared_dialogue(workspace.path(), sessions.path(), Answer::new(false, None)).await;
    let provenance = InputProvenance::local(InputSource::Tui);

    let reply = ask(
        &controller,
        "explain it",
        Some("shared-input-2"),
        Some(provenance),
    )
    .await
    .expect("dialogue")
    .expect("reply");

    assert_eq!(reply.text, "handled");
    let queued = queued(&controller);
    assert_eq!(queued.len(), 2, "{queued:?}");
    assert_eq!(
        queued[0],
        user_message("explain it", "shared-input-2", Some(provenance))
    );
    assert_eq!(queued[1].input_provenance, None);
    assert_eq!(queued[1].text, "Approval dialogue: handled");
}

#[tokio::test]
async fn approval_withdrawn_returns_after_the_request_leaves_and_the_dialogue_lock_frees() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let (controller, approvals, id) =
        bash_dialogue(workspace.path(), sessions.path(), Answer::new(false, None)).await;
    let controller = Arc::new(controller);
    let session_id = controller.info().session_id;

    let waiting = Arc::clone(&controller);
    let wait_id = id.clone();
    let withdrawn = tokio::spawn(async move { waiting.approval_withdrawn(&wait_id).await });
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(!withdrawn.is_finished(), "the request is still pending");

    // The request leaves while a dialogue holds the serial lock.
    let held = controller.approval_control.lock().await;
    approvals.discard(&session_id, &id);
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    assert!(!withdrawn.is_finished(), "a dialogue still holds the lock");

    drop(held);
    tokio::time::timeout(std::time::Duration::from_secs(5), withdrawn)
        .await
        .expect("returns once the lock is free")
        .expect("task");
}
