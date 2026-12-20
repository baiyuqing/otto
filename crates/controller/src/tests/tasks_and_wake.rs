//! Task view and wake claim tests.

use super::*;

#[tokio::test]
async fn a_runner_exposes_its_task_view_and_has_no_wake_without_pending_input() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let mut builder = builder(workspace.path(), sessions.path());
    builder.shared_mut().config.agents.enabled = Some(false);
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).expect("session");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("runner");
    let info = builder.runtime_info(&runtime);
    let controller = Controller::new(builder, true, session, runner, info);

    assert!(controller.tasks().is_some());
    assert!(controller.prepare_wake().expect("prepare").is_none());
    controller
        .runner()
        .expect("runner")
        .mailbox()
        .push(otto_core::inbox::Notification {
            kind: Some(NotificationKind::UserMessage),
            text: "change course".to_string(),
            ..Default::default()
        });
    controller
        .prepare_wake()
        .expect("prepare")
        .expect("queued user input claims a wake")
        .cancel();
}

/// The registry is reachable through the view, and an empty inbox still
/// admits no wake turn.
#[tokio::test]
async fn a_runner_with_an_empty_registry_exposes_it_but_admits_no_wake() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;

    let tasks = controller.tasks().expect("registry");
    assert!(tasks.list().is_empty());
    assert_eq!(tasks.pending(), 0);
    assert!(controller.prepare_wake().expect("prepare").is_none());
    controller.begin_operation().expect("admit");
}

/// A pending notification claims a turn, and dropping the claim without
/// running it releases it.
#[tokio::test]
async fn a_pending_notification_claims_a_wake_turn() {
    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let controller = controller(workspace.path(), sessions.path()).await;
    controller
        .current_runner()
        .expect("runner")
        .tasks()
        .expect("registry")
        .notifications()
        .push(otto_core::inbox::Notification {
            text: "[task-notification] task t1 succeeded".to_string(),
            ..otto_core::inbox::Notification::default()
        });

    let wake = controller
        .prepare_wake()
        .expect("prepare")
        .expect("claimed");
    assert_eq!(
        controller.begin_operation().expect_err("busy"),
        PROMPT_ACTIVE
    );
    wake.cancel();
    controller.begin_operation().expect("admit");
}

/// A wake turn resumes an interrupted turn only while its automatic resume is
/// unused, and the value is the one `run` uses.
#[tokio::test]
async fn a_wake_resumes_an_interrupted_turn_only_while_its_resume_is_unused() {
    use otto_transcript::{Session, TURN_CUSTOM_TYPE, TurnRecord, TurnTrigger, encode_turn_record};

    for (attempt, resumes) in [(1, true), (2, false)] {
        let workspace = tempfile::tempdir().expect("workspace");
        let sessions = tempfile::tempdir().expect("sessions");
        let controller = controller(workspace.path(), sessions.path()).await;
        let record = TurnRecord::started("t1", TurnTrigger::User, attempt, None);
        controller
            .current_session()
            .append_custom(TURN_CUSTOM_TYPE, &encode_turn_record(&record))
            .await
            .expect("interrupted turn record");
        controller
            .notification_mailbox()
            .expect("mailbox")
            .push(otto_core::inbox::Notification {
                text: "pending".to_string(),
                ..otto_core::inbox::Notification::default()
            });
        let wake = controller.prepare_wake().expect("prepare").expect("wake");
        assert_eq!(
            wake.resumes_interrupted_turn(),
            resumes,
            "attempt {attempt}"
        );
        assert!(
            controller.resumes_interrupted_turn(),
            "the session was interrupted"
        );
    }
}

/// A wake turn run through `run_with_channel` after a restart that left an
/// interrupted task with journaled, not-started follow-ups: the task begun by
/// `run_with_channel` adopts them, so the wake step must not begin the resumed
/// task a second time ("a task is already active"). Each follow-up runs once,
/// in order.
#[tokio::test]
async fn a_wake_resuming_an_interrupted_task_runs_its_followups_once_in_order() {
    use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};
    use otto_transcript::{Session, TURN_CUSTOM_TYPE, TurnRecord, TurnTrigger, encode_turn_record};

    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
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
    let controller = controller(workspace.path(), sessions.path()).await;
    controller
        .current_session()
        .append(user("earlier request"))
        .await
        .expect("earlier turn");
    let session_path = controller.info().session_path;

    // The earlier process journaled two follow-ups and was lost: the task is
    // never finished, and its turn record has no end.
    let runner = controller.runner().expect("runner");
    let session_id = runner.session().header().id.clone();
    let task = runner
        .task_control()
        .begin(&session_id, "interrupted task")
        .expect("task");
    runner
        .task_control()
        .queue_followup("first follow-up")
        .expect("first");
    runner
        .task_control()
        .queue_followup("second follow-up")
        .expect("second");
    std::mem::forget(task);
    controller
        .current_session()
        .append_custom(
            TURN_CUSTOM_TYPE,
            &encode_turn_record(&TurnRecord::started("t1", TurnTrigger::User, 1, None)),
        )
        .await
        .expect("interrupted turn record");
    // The restart: a replacement runner with a new task control reads the same
    // journal files. Another session is open first because resuming the open
    // session is a no-op.
    controller.new_session().await.expect("another session");
    controller
        .resume_session(&session_path)
        .await
        .expect("reopen the session");
    controller
        .notification_mailbox()
        .expect("mailbox")
        .push(otto_core::inbox::Notification {
            text: "pending".to_string(),
            ..otto_core::inbox::Notification::default()
        });

    let wake = controller.prepare_wake().expect("prepare").expect("wake");
    assert!(wake.resumes_interrupted_turn());
    let stop = controller
        .run_with_channel(
            Step::Wake(wake),
            None,
            None,
            &mut |_| {},
            &CancellationToken::new(),
            |_| async { ApprovalDecision::Deny },
        )
        .await
        .expect("the wake turn that resumes the task is not an error");
    assert_eq!(stop, Stop::EndTurn);

    let followups: Vec<String> = controller
        .current_session()
        .messages()
        .into_iter()
        .filter(|message| message.context_type == "agent_followup")
        .map(|message| message.text())
        .collect();
    assert_eq!(followups.len(), 2, "{followups:?}");
    assert!(followups[0].contains("first follow-up"), "{followups:?}");
    assert!(followups[1].contains("second follow-up"), "{followups:?}");
    assert_eq!(
        provider.requests().len(),
        3,
        "one wake turn and one turn per follow-up"
    );
}

/// The counterpart of the test above: without an interrupted turn record, a
/// wake turn does not resume the earlier task. Its journaled follow-ups are
/// discarded with one persisted notice and never reach the provider.
#[tokio::test]
async fn a_wake_without_an_interrupted_turn_discards_journaled_followups_with_a_notice() {
    use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};
    use otto_transcript::Session;

    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            assistant_text("wake done", Usage::default()),
            assistant_text("a follow-up must not run", Usage::default()),
        ],
    );
    let home = workspace.path().to_string_lossy().into_owned();
    let _provider_guard = otto_assembly::fixtures::register_provider(home, provider.clone());
    let controller = controller(workspace.path(), sessions.path()).await;
    controller
        .current_session()
        .append(user("earlier request"))
        .await
        .expect("earlier turn");
    let session_path = controller.info().session_path;

    // The earlier process journaled two follow-ups and was lost before it
    // wrote any turn record.
    let runner = controller.runner().expect("runner");
    let session_id = runner.session().header().id.clone();
    let task = runner
        .task_control()
        .begin(&session_id, "earlier task")
        .expect("task");
    runner
        .task_control()
        .queue_followup("first follow-up")
        .expect("first");
    runner
        .task_control()
        .queue_followup("second follow-up")
        .expect("second");
    std::mem::forget(task);
    controller.new_session().await.expect("another session");
    controller
        .resume_session(&session_path)
        .await
        .expect("reopen the session");
    controller
        .notification_mailbox()
        .expect("mailbox")
        .push(otto_core::inbox::Notification {
            text: "pending".to_string(),
            ..otto_core::inbox::Notification::default()
        });

    let wake = controller.prepare_wake().expect("prepare").expect("wake");
    assert!(!wake.resumes_interrupted_turn());
    let stop = controller
        .run_with_channel(
            Step::Wake(wake),
            None,
            None,
            &mut |_| {},
            &CancellationToken::new(),
            |_| async { ApprovalDecision::Deny },
        )
        .await
        .expect("wake turn");
    assert_eq!(stop, Stop::EndTurn);

    let followups: Vec<String> = controller
        .current_session()
        .messages()
        .into_iter()
        .filter(|message| message.context_type == "agent_followup")
        .map(|message| message.text())
        .collect();
    assert_eq!(
        followups,
        [
            "2 agent-scheduled follow-up(s) from an earlier task were not run because Otto stopped before they started. Schedule them again if they are still needed."
        ]
    );
    assert_eq!(provider.requests().len(), 1, "only the wake turn runs");
}

/// The direct `WakeOperation::run` path (terminal frontends): no task is
/// active, so a wake that resumes an interrupted task runs that task's
/// journaled follow-ups itself after the wake turn, in order, when the turn
/// succeeded and was not canceled.
#[tokio::test]
async fn a_direct_wake_run_resuming_an_interrupted_task_runs_its_followups() {
    use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};
    use otto_transcript::{Session, TURN_CUSTOM_TYPE, TurnRecord, TurnTrigger, encode_turn_record};

    let workspace = tempfile::tempdir().expect("workspace");
    let sessions = tempfile::tempdir().expect("sessions");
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
    let controller = controller(workspace.path(), sessions.path()).await;
    controller
        .current_session()
        .append(user("earlier request"))
        .await
        .expect("earlier turn");
    let session_path = controller.info().session_path;

    let runner = controller.runner().expect("runner");
    let session_id = runner.session().header().id.clone();
    let task = runner
        .task_control()
        .begin(&session_id, "interrupted task")
        .expect("task");
    for text in ["first follow-up", "second follow-up"] {
        runner.task_control().queue_followup(text).expect("journal");
    }
    std::mem::forget(task);
    controller
        .current_session()
        .append_custom(
            TURN_CUSTOM_TYPE,
            &encode_turn_record(&TurnRecord::started("t1", TurnTrigger::User, 1, None)),
        )
        .await
        .expect("interrupted turn record");
    controller.new_session().await.expect("another session");
    controller
        .resume_session(&session_path)
        .await
        .expect("reopen the session");
    controller
        .notification_mailbox()
        .expect("mailbox")
        .push(otto_core::inbox::Notification {
            text: "pending".to_string(),
            ..otto_core::inbox::Notification::default()
        });

    let wake = controller.prepare_wake().expect("prepare").expect("wake");
    assert!(wake.resumes_interrupted_turn());
    wake.run(&mut |_| {}, &CancellationToken::new())
        .await
        .expect("wake turn");

    let followups: Vec<String> = controller
        .current_session()
        .messages()
        .into_iter()
        .filter(|message| message.context_type == "agent_followup")
        .map(|message| message.text())
        .collect();
    assert_eq!(followups.len(), 2, "{followups:?}");
    assert!(followups[0].contains("first follow-up"), "{followups:?}");
    assert!(followups[1].contains("second follow-up"), "{followups:?}");
    assert_eq!(
        provider.requests().len(),
        3,
        "one wake turn and one turn per follow-up"
    );
}
