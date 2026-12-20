//! Tests of steering, step interruption, active-input admission and the
//! control dialogue entry while a turn runs.

use super::*;
use otto_core::{
    model::{FinishReason, Role},
    operation::OperationControl,
    provider::{Provider, ProviderSettlement, Request, Response, StreamSink},
};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::oneshot;

/// The bound on every wait for a spawned turn.
const WAIT: Duration = Duration::from_secs(30);

/// Holds its first call until released and answers every call with `done`.
struct GatedProvider {
    calls: AtomicUsize,
    started: Mutex<Option<oneshot::Sender<()>>>,
    release: Mutex<Option<oneshot::Receiver<()>>>,
}

#[async_trait::async_trait]
impl Provider for GatedProvider {
    async fn complete(
        &self,
        _: &Request,
        _: StreamSink<'_>,
        _: &dyn OperationControl,
    ) -> ProviderSettlement {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let started = self.started.lock().unwrap().take();
            let release = self.release.lock().unwrap().take();
            if let Some(started) = started {
                let _ = started.send(());
            }
            if let Some(release) = release {
                let _ = release.await;
            }
        }
        ProviderSettlement::succeeded(
            Response {
                message: Message {
                    role: Role::Assistant,
                    blocks: vec![Block::text("done")],
                    finish_reason: Some(FinishReason::Stop),
                    ..Message::default()
                },
                ..Response::default()
            },
            1,
        )
    }
}

struct Gate {
    controller: Arc<Controller>,
    started: oneshot::Receiver<()>,
    release: oneshot::Sender<()>,
    _dirs: [tempfile::TempDir; 2],
}

/// A controller whose scripted runner holds its first provider call. `journal`
/// becomes the steering journal of the runner.
fn gated_controller(journal: Option<Arc<dyn otto_core::mailbox::Mailbox>>) -> Gate {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let builder = otto_assembly::fixtures::builder(workspace.path(), sessions.path());
    let runtime = otto_assembly::fixtures::initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    let (started_tx, started) = oneshot::channel();
    let (release, release_rx) = oneshot::channel();
    let provider = Arc::new(GatedProvider {
        calls: AtomicUsize::new(0),
        started: Mutex::new(Some(started_tx)),
        release: Mutex::new(Some(release_rx)),
    });
    let runner = Runner::scripted(
        session.clone(),
        provider as Arc<dyn Provider + Send + Sync>,
        Arc::new(otto_subagent::tasks::Tasks::new()),
    );
    if let Some(journal) = journal {
        runner.steering().set_journal(journal);
    }
    let info = builder.runtime_info(&runtime);
    Gate {
        controller: Arc::new(Controller::new(builder, true, session, runner, info)),
        started,
        release,
        _dirs: [workspace, sessions],
    }
}

/// Starts a user turn and returns once its first provider call is held.
async fn start_turn(
    controller: &Arc<Controller>,
    started: oneshot::Receiver<()>,
) -> tokio::task::JoinHandle<Result<(), AgentError>> {
    let active = Arc::clone(controller);
    let turn = tokio::spawn(async move {
        active
            .prompt("original task", &mut |_| {}, &CancellationToken::new())
            .await
    });
    tokio::time::timeout(WAIT, started).await.unwrap().unwrap();
    turn
}

#[test]
fn interrupt_refusals_have_stable_codes_and_messages() {
    let cases = [
        (
            InterruptRefusal::ApprovalPending,
            "approval_pending",
            "The task is waiting for approval; Ctrl+C cancels the turn.",
        ),
        (
            InterruptRefusal::NoGuidance,
            "no_queued_guidance",
            "No queued guidance; Esc again cancels the turn.",
        ),
        (
            InterruptRefusal::Unavailable("controller is closed".into()),
            "task_control_unavailable",
            "controller is closed",
        ),
    ];
    for (refusal, code, message) in cases {
        assert_eq!(refusal.code(), code);
        assert_eq!(refusal.message(), message);
        assert_eq!(refusal.to_string(), message);
    }
}

#[tokio::test]
async fn queued_guidance_is_listed_and_counted_by_an_interrupt() {
    let gate = gated_controller(None);
    let controller = &gate.controller;
    assert!(controller.steering_messages().unwrap().is_empty());
    assert_eq!(
        controller.interrupt_step(),
        Err(InterruptRefusal::NoGuidance),
        "no run is active"
    );
    let turn = start_turn(controller, gate.started).await;
    assert_eq!(
        controller.interrupt_step(),
        Err(InterruptRefusal::NoGuidance),
        "the run has no guidance queued"
    );
    controller.steer("first guidance").unwrap();
    controller.steer("second guidance").unwrap();
    let listed: Vec<(String, otto_agent::steering::Status)> = controller
        .steering_messages()
        .unwrap()
        .into_iter()
        .map(|message| (message.text, message.status))
        .collect();
    assert_eq!(
        listed,
        [
            (
                "first guidance".to_owned(),
                otto_agent::steering::Status::Queued
            ),
            (
                "second guidance".to_owned(),
                otto_agent::steering::Status::Queued
            ),
        ]
    );
    assert_eq!(controller.interrupt_step(), Ok(2));
    let _ = gate.release.send(());
    tokio::time::timeout(WAIT, turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

/// Guidance whose journal entry cannot be saved is an error for the caller,
/// not an idle controller that may start a new turn with the text.
#[tokio::test]
async fn active_input_that_cannot_be_saved_is_an_error() {
    let journal = Arc::new(otto_core::inbox::Inbox::default());
    journal.set_persist(Box::new(|_| Err("disk full".into())));
    let gate = gated_controller(Some(journal));
    let controller = &gate.controller;
    let turn = start_turn(controller, gate.started).await;
    assert_eq!(
        controller.admit_active_input_with_provenance("guidance", None, None),
        Err(otto_assembly::task_control::INPUT_NOT_PERSISTED.to_owned())
    );
    let _ = gate.release.send(());
    tokio::time::timeout(WAIT, turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

/// A run that accepts guidance while no task of the session is active (the
/// task ended after the run's ticket was read) reports the input as idle.
#[tokio::test]
async fn active_input_for_a_run_without_its_task_is_idle() {
    let gate = gated_controller(None);
    let controller = &gate.controller;
    let runner = controller.runner().unwrap();
    let run = tokio::spawn(async move {
        let budget = runner.begin_root_turn();
        runner
            .run_with_system_context(
                "untracked run",
                "",
                BudgetScope::Shared(budget),
                &mut |_| {},
                &CancellationToken::new(),
            )
            .await
    });
    tokio::time::timeout(WAIT, gate.started)
        .await
        .unwrap()
        .unwrap();
    assert!(controller.runner().unwrap().steering().ticket().is_some());
    assert_eq!(
        controller.admit_active_input_with_provenance("guidance", None, None),
        Ok(ActiveInputAdmission::Idle)
    );
    let _ = gate.release.send(());
    tokio::time::timeout(WAIT, run)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn the_control_dialogue_checks_the_client_input_id() {
    let gate = gated_controller(None);
    let controller = &gate.controller;
    let cancel = CancellationToken::new();
    let valid = controller
        .control_message_with_provenance("progress?", None, Some("client:input-1"), None, &cancel)
        .await;
    assert!(
        matches!(valid, Ok(None)),
        "a valid id with no active run leaves the text to the caller: {valid:?}"
    );
    let invalid = controller
        .control_message_with_provenance("progress?", None, Some("not valid"), None, &cancel)
        .await;
    assert!(
        matches!(&invalid, Err(error) if error == "invalid input_id"),
        "{invalid:?}"
    );
}

/// The run ends while the control dialogue waits for the approval-control
/// lock: the ticket it read is stale, so the text goes back to the caller.
#[tokio::test]
async fn the_control_dialogue_returns_the_text_when_the_run_ended_while_it_waited() {
    let gate = gated_controller(None);
    let controller = &gate.controller;
    let turn = start_turn(controller, gate.started).await;
    let serial = controller.approval_control.lock().await;
    let cancel = CancellationToken::new();
    let call = controller.control_message_with_provenance("progress?", None, None, None, &cancel);
    tokio::pin!(call);
    assert!(
        tokio::time::timeout(Duration::from_millis(10), &mut call)
            .await
            .is_err(),
        "the dialogue waits for the lock"
    );
    let _ = gate.release.send(());
    tokio::time::timeout(WAIT, turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(controller.runner().unwrap().steering().ticket(), None);
    drop(serial);
    let reply = tokio::time::timeout(WAIT, call).await.unwrap();
    assert!(matches!(reply, Ok(None)), "{reply:?}");
}
