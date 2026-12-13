use super::*;
use otto_core::goal::{Goal, OpenExecution};

#[tokio::test]
async fn goal_stop_distinguishes_user_cancellation_from_runtime_interruption() {
    for (reason, expected) in [
        (OperationStopReason::UserCancellation, OpenExecution::Paused),
        (OperationStopReason::Shutdown, OpenExecution::Interrupted),
        (OperationStopReason::Migration, OpenExecution::Interrupted),
        (
            OperationStopReason::TransportLost,
            OpenExecution::Interrupted,
        ),
        (OperationStopReason::ProcessLost, OpenExecution::Interrupted),
    ] {
        let session = MemorySession::new();
        let goal = Goal::new_draft(
            1,
            "Verify the export".into(),
            vec!["Export tests pass".into()],
            2,
        )
        .unwrap()
        .activate(None)
        .unwrap();
        assert!(session.compare_and_set_goal(None, &goal).await.unwrap());
        let agent = Agent::new(
            ScriptedProvider::new(vec![]),
            EchoExecutor,
            session,
            test_options(),
        );
        agent
            .record_goal_stop(
                &AgentError::Provider(ProviderError::Cancelled),
                Some(reason),
            )
            .await
            .unwrap();
        assert_eq!(
            agent.session().goal().unwrap().open_execution(),
            Some(&expected)
        );
    }
}

#[tokio::test]
async fn goal_final_without_disposition_gets_one_correction_and_stays_open() {
    use otto_core::goal::{Goal, OpenExecution};

    let provider = ScriptedProvider::new(vec![
        (Vec::new(), assistant_text()),
        (Vec::new(), assistant_tool_call()),
        (Vec::new(), assistant_text()),
    ]);
    let session = MemorySession::new();
    let goal = Goal::new_draft(
        1,
        "Fix duplicate exports".into(),
        vec!["Repeated request creates one file".into()],
        2,
    )
    .unwrap()
    .activate(None)
    .unwrap();
    assert!(session.compare_and_set_goal(None, &goal).await.unwrap());
    let agent = Agent::new(provider, EchoExecutor, session, test_options());
    let result = agent
        .run("Continue the goal", &mut |_| {}, &CancellationToken::new())
        .await;
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Goal remains open")
    );
    let requests = agent.provider().requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].system_prompt, requests[1].system_prompt);
    assert_eq!(requests[1].system_prompt, requests[2].system_prompt);
    let correction = requests[1].messages.last().unwrap();
    assert_eq!(correction.role, Role::Context);
    assert!(correction.text().contains("previous final"));
    assert!(
        !requests[2]
            .messages
            .iter()
            .any(|m| m.text().contains("previous final"))
    );
    let goal = agent.session().goal().expect("saved goal");
    assert_eq!(goal.open_execution(), Some(&OpenExecution::Interrupted));
}

#[tokio::test]
async fn paused_goal_records_late_child_result_without_calling_provider() {
    use otto_core::goal::Goal;

    let session = MemorySession::new();
    let goal = Goal::new_draft(
        1,
        "Verify the export".into(),
        vec!["Export tests pass".into()],
        2,
    )
    .unwrap()
    .activate(None)
    .unwrap()
    .link_child("t1".into())
    .unwrap()
    .pause(String::new())
    .unwrap();
    assert!(session.compare_and_set_goal(None, &goal).await.unwrap());
    let inbox = Arc::new(otto_core::inbox::Inbox::new(None));
    inbox.push(otto_core::inbox::Notification {
        task_id: "t1".into(),
        kind: Some(otto_core::inbox::NotificationKind::TaskFinished),
        text: "Late result".into(),
        ..Default::default()
    });
    let mut options = test_options();
    options.mailbox = inbox.clone();
    let agent = Agent::new(
        ScriptedProvider::new(vec![(Vec::new(), assistant_text())]),
        EchoExecutor,
        session,
        options,
    );
    agent
        .run("", &mut |_| {}, &CancellationToken::new())
        .await
        .unwrap();
    assert!(agent.provider().requests.lock().unwrap().is_empty());
    assert_eq!(agent.session().goal(), Some(goal));
    assert!(
        agent
            .session()
            .messages()
            .iter()
            .any(|message| message.text().contains("Late result"))
    );
    inbox.push(otto_core::inbox::Notification {
        task_id: "unrelated".into(),
        kind: Some(otto_core::inbox::NotificationKind::TaskFinished),
        ..Default::default()
    });
    agent
        .run("", &mut |_| {}, &Default::default())
        .await
        .unwrap();
    assert_eq!(agent.provider().requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn goal_wait_reconciles_missing_child_without_a_notification() {
    use otto_core::goal::{Goal, OpenExecution};

    let session = MemorySession::new();
    let goal = Goal::new_draft(
        1,
        "Verify the export".into(),
        vec!["Export tests pass".into()],
        2,
    )
    .unwrap()
    .activate(None)
    .unwrap()
    .wait_for_children(vec!["removed-child".into()])
    .unwrap();
    assert!(session.compare_and_set_goal(None, &goal).await.unwrap());
    let mut options = test_options();
    options.goal_children = Some(Arc::new(|| vec![("unrelated".into(), false)]));
    let agent = Agent::new(
        ScriptedProvider::new(vec![]),
        EchoExecutor,
        session,
        options,
    );
    agent.wake_waiting_goal().await.unwrap();
    let resumed = agent.session().goal().unwrap();
    assert_eq!(resumed.open_execution(), Some(&OpenExecution::Ready));
    assert!(resumed.waiting_children().is_empty());
}
