//! Run-loop tests: the admission preflight of an ordinary turn applies the
//! provider egress guard to the queued notifications and the new input.

use super::*;

fn heuristic_credential() -> String {
    ["gh", "p_", "abcdefghijkl", "mnopqrstuvwx"].concat()
}

fn agent_with(
    inbox: Arc<Inbox>,
    redactor: Redactor,
) -> Agent<FakeProvider, EchoExecutor, MemorySession> {
    Agent::with_redactor(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            mailbox: inbox,
            ..options()
        },
        redactor,
    )
}

fn queued(kind: NotificationKind, task_id: &str) -> Arc<Inbox> {
    let inbox = Arc::new(Inbox::default());
    inbox.push(Notification {
        task_id: task_id.into(),
        kind: Some(kind),
        text: "notice".into(),
        usage: None,
        ..Default::default()
    });
    inbox
}

fn image() -> Block {
    Block {
        block_type: BlockType::Image,
        data: "aW1hZ2U=".into(),
        mime_type: "image/png".into(),
        ..Block::default()
    }
}

#[test]
fn an_unsafe_input_id_blocks_a_turn_that_adds_input() {
    let agent = agent_with(Arc::new(Inbox::default()), Redactor::new(&[]));
    agent.set_next_input_id(Some(heuristic_credential()));
    for (text, images, followup) in [
        ("hello", Vec::new(), false),
        ("hello", Vec::new(), true),
        ("", vec![image()], false),
    ] {
        let error = agent
            .preflight_ordinary_turn(text, &images, "", followup)
            .expect_err("the input id reaches the request");
        assert!(
            matches!(error, AgentError::ProviderEgressSecret),
            "{text:?}: {error:?}"
        );
    }
}

#[test]
fn a_turn_without_new_input_does_not_carry_the_input_id() {
    let agent = agent_with(Arc::new(Inbox::default()), Redactor::new(&[]));
    agent.set_next_input_id(Some(heuristic_credential()));
    for text in ["", " \t\r\n"] {
        agent
            .preflight_ordinary_turn(text, &[], "", false)
            .expect("no input message is built, so the input id is not sent");
    }
}

#[test]
fn a_task_notification_carries_its_task_id_and_a_user_message_does_not() {
    const TASK_ID: &str = "t424242424242";
    let redactor = || Redactor::new(&[TASK_ID.to_owned()]);
    let error = agent_with(queued(NotificationKind::TaskFinished, TASK_ID), redactor())
        .preflight_ordinary_turn("hello", &[], "", false)
        .expect_err("the task id is request metadata");
    assert!(
        matches!(error, AgentError::ProviderEgressSecret),
        "{error:?}"
    );

    agent_with(queued(NotificationKind::UserMessage, TASK_ID), redactor())
        .preflight_ordinary_turn("hello", &[], "", false)
        .expect("a user message carries no task metadata");
}

#[test]
fn the_context_type_of_a_notification_is_guarded() {
    // A configured value that occurs in the context type `task_notification`.
    let redactor = || Redactor::new(&["task_notification".to_owned()]);
    let error = agent_with(queued(NotificationKind::TaskFinished, "t1"), redactor())
        .preflight_ordinary_turn("hello", &[], "", false)
        .expect_err("the context type is a protected field");
    assert!(
        matches!(error, AgentError::ProviderEgressSecret),
        "{error:?}"
    );

    agent_with(queued(NotificationKind::UserMessage, "t1"), redactor())
        .preflight_ordinary_turn("hello", &[], "", false)
        .expect("a user message has no context type");
}

#[test]
fn the_follow_up_context_type_is_guarded() {
    // A configured value that occurs in the context type `agent_followup`.
    let agent = agent_with(
        Arc::new(Inbox::default()),
        Redactor::new(&["agent_followup".to_owned()]),
    );
    let error = agent
        .preflight_ordinary_turn("hello", &[], "", true)
        .expect_err("a follow-up is a context message of type agent_followup");
    assert!(
        matches!(error, AgentError::ProviderEgressSecret),
        "{error:?}"
    );
    agent
        .preflight_ordinary_turn("hello", &[], "", false)
        .expect("a user turn has no context type");
}
