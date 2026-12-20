//! Tests of the prompt entry points: image admission, the follow-up notices,
//! the resumed follow-ups of a wake turn, compaction and the local-recall turn.

use super::*;
use otto_core::budget::{BudgetKind, Exceeded};
use otto_core::model::Role;
use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};
use otto_transcript::{
    Session as _, TURN_CUSTOM_TYPE, TurnRecord, TurnTrigger, encode_turn_record,
};
use std::num::NonZeroU64;

const IMAGES_REFUSED: &str = "Images cannot be queued or used as steering; wait for the active turn and approvals to finish, then submit again.";
const NOT_AN_IMAGE: &str =
    "Attachment must be a typed image block; remove it and attach an image again.";

fn exceeded(kind: BudgetKind, limit: u64, used: u64) -> Exceeded {
    Exceeded {
        kind,
        limit: NonZeroU64::new(limit).unwrap(),
        used,
    }
}

#[test]
fn the_budget_skip_notice_names_the_used_up_budget() {
    assert_eq!(
        budget_skip_notice(exceeded(BudgetKind::Duration, 60, 61)),
        "An agent-scheduled follow-up was not run because the active-time budget of this turn is used up \
         (61 of 60 seconds of active time used by this root turn ([agent.budget].max_duration)). \
         Send a new message to continue."
    );
    assert_eq!(
        budget_skip_notice(exceeded(BudgetKind::Tokens, 1000, 1200)),
        "An agent-scheduled follow-up was not run because the token budget of this turn is used up \
         (1200 of 1000 tokens used in this turn ([agent.budget].max_tokens)). \
         Send a new message to continue."
    );
}

fn error_text(result: Result<(), AgentError>) -> String {
    match result {
        Err(AgentError::Other(text)) => text,
        other => panic!("expected AgentError::Other, got {other:?}"),
    }
}

/// Without an active turn or a pending approval the runner validates the
/// attachments: a text block is not an image.
#[tokio::test]
async fn an_idle_controller_leaves_attachment_validation_to_the_runner() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = crate::fixtures::controller(workspace.path(), sessions.path()).await;
    assert!(controller.validate_images(&[]).is_ok());
    assert_eq!(
        error_text(controller.validate_images(&[Block::text("not an image")])),
        NOT_AN_IMAGE
    );
}

/// A pending approval refuses attachments before the runner looks at them,
/// and an empty attachment list is still accepted.
#[tokio::test]
async fn a_pending_approval_refuses_attachments_but_not_an_empty_list() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let (controller, approvals, _) =
        crate::controller_with_approvals(workspace.path(), sessions.path()).await;
    let session_id = controller.info().session_id;
    approvals.request(&session_id, "git push");
    assert!(controller.pending_approval().is_some());
    assert!(
        !controller.runner().unwrap().task_control().is_active(),
        "the refusal comes from the approval alone"
    );
    assert_eq!(
        error_text(controller.validate_images(&[Block::text("not an image")])),
        IMAGES_REFUSED
    );
    assert!(controller.validate_images(&[]).is_ok());
}

/// A manual compaction of an empty session reports a no-op result.
#[tokio::test]
async fn compacting_an_empty_session_reports_a_noop() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = crate::fixtures::controller(workspace.path(), sessions.path()).await;
    let mut completed = Vec::new();
    let result = controller
        .compact(
            "",
            &mut |event| {
                if let otto_agent::Event::CompactionCompleted { compaction } = event {
                    completed.push(compaction.noop);
                }
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(result.noop);
    assert_eq!(completed, [true]);
}

#[tokio::test]
async fn a_local_recall_turn_sends_the_prompt_and_records_the_answer() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("answer", Usage::default())]);
    let home = workspace.path().to_string_lossy().into_owned();
    let _provider_guard = otto_assembly::fixtures::register_provider(home, provider.clone());
    let controller = crate::fixtures::controller(workspace.path(), sessions.path()).await;
    controller
        .prompt_with_local_recall(
            "hello",
            &mut |_| {},
            &CancellationToken::new(),
            Vec::new(),
            &mut |_| {},
        )
        .await
        .unwrap();
    assert_eq!(provider.requests().len(), 1);
    let texts: Vec<(Role, String)> = controller
        .current_session()
        .messages()
        .into_iter()
        .filter(|message| matches!(message.role, Role::User | Role::Assistant))
        .map(|message| (message.role.clone(), message.text()))
        .collect();
    assert_eq!(
        texts,
        [
            (Role::User, "hello".to_owned()),
            (Role::Assistant, "answer".to_owned())
        ]
    );
}

/// Leaves two journaled, not-started follow-ups of an unfinished task, as
/// process loss does, and reopens the session with a new runner that reads
/// the journal. With `interrupted` the turn record of that task has no end.
async fn controller_after_process_loss(
    workspace: &std::path::Path,
    sessions: &std::path::Path,
    interrupted: bool,
) -> Controller {
    let controller = crate::fixtures::controller(workspace, sessions).await;
    controller
        .current_session()
        .append(otto_assembly::fixtures::user("earlier request"))
        .await
        .unwrap();
    let session_path = controller.info().session_path;
    let runner = controller.runner().unwrap();
    let session_id = runner.session().header().id.clone();
    let task = runner
        .task_control()
        .begin(&session_id, "interrupted task")
        .unwrap();
    for text in ["first follow-up", "second follow-up"] {
        runner.task_control().queue_followup(text).unwrap();
    }
    std::mem::forget(task);
    if interrupted {
        controller
            .current_session()
            .append_custom(
                TURN_CUSTOM_TYPE,
                &encode_turn_record(&TurnRecord::started("t1", TurnTrigger::User, 1, None)),
            )
            .await
            .unwrap();
    }
    controller.new_session().await.unwrap();
    controller.resume_session(&session_path).await.unwrap();
    controller
}

fn followup_messages(controller: &Controller) -> Vec<Message> {
    controller
        .current_session()
        .messages()
        .into_iter()
        .filter(|message| message.context_type == "agent_followup")
        .collect()
}

/// A new task discards the follow-ups an earlier process left and records
/// one persisted, displayed notice, also emitted as a task report.
#[tokio::test]
async fn a_new_task_records_the_followups_otto_did_not_run() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let home = workspace.path().to_string_lossy().into_owned();
    let _provider_guard = otto_assembly::fixtures::register_provider(home, provider.clone());
    let controller = controller_after_process_loss(workspace.path(), sessions.path(), false).await;
    let expected = "2 agent-scheduled follow-up(s) from an earlier task were not run because Otto stopped before they started. Schedule them again if they are still needed.";
    let before = chrono::Utc::now();
    let mut reports = Vec::new();
    controller
        .prompt(
            "new task",
            &mut |event| {
                if let otto_agent::Event::Notification {
                    kind,
                    task_id,
                    text,
                    ..
                } = event
                {
                    reports.push((kind, task_id, text));
                }
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    let notices = followup_messages(&controller);
    assert_eq!(notices.len(), 1, "{notices:?}");
    let notice = &notices[0];
    assert_eq!(notice.role, Role::Context);
    assert_eq!(notice.text(), expected);
    assert!(notice.display);
    assert!(notice.created_at >= before, "{}", notice.created_at);
    assert_eq!(
        reports,
        [(
            Some(NotificationKind::TaskReport),
            "agent_followup".to_owned(),
            expected.to_owned()
        )]
    );
    assert_eq!(provider.requests().len(), 1, "no discarded follow-up ran");
}

/// A wake turn claimed and run on its own (`WakeOperation::run`) that resumes
/// an interrupted task runs that task's journaled follow-ups after its step.
#[tokio::test]
async fn a_resuming_wake_run_on_its_own_runs_the_journaled_followups() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            assistant_text("wake done", Usage::default()),
            assistant_text("first done", Usage::default()),
            assistant_text("second done", Usage::default()),
        ],
    );
    let home = workspace.path().to_string_lossy().into_owned();
    let _provider_guard = otto_assembly::fixtures::register_provider(home, provider.clone());
    let controller = controller_after_process_loss(workspace.path(), sessions.path(), true).await;
    controller
        .notification_mailbox()
        .unwrap()
        .push(otto_core::inbox::Notification {
            text: "pending".to_string(),
            ..otto_core::inbox::Notification::default()
        });
    let wake = controller.prepare_wake().unwrap().expect("wake");
    assert!(wake.resumes_interrupted_turn());
    wake.run(&mut |_| {}, &CancellationToken::new())
        .await
        .unwrap();
    let followups: Vec<String> = followup_messages(&controller)
        .iter()
        .map(Message::text)
        .collect();
    // The agent loop records each follow-up step under the `[Agent follow-up]` label.
    assert_eq!(
        followups,
        [
            "[Agent follow-up]\nfirst follow-up",
            "[Agent follow-up]\nsecond follow-up"
        ]
    );
    assert_eq!(provider.requests().len(), 3);
}
