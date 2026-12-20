//! Run-loop tests: the session start notice, a turn cancellation inside a
//! provider call, and the paused-goal wake rule.

use super::*;
use crate::hooks::{Hooks, Response as HookResponse};
use serde_json::Value;

/// Answers `session_start` with a notice and every other event with nothing.
struct StartNoticeHooks;

#[async_trait::async_trait]
impl Hooks for StartNoticeHooks {
    fn handles(&self, event: &str) -> bool {
        event == "session_start"
    }

    async fn run(
        &self,
        event: &str,
        _data: Value,
        _: &dyn OperationControl,
    ) -> Result<HookResponse, String> {
        Ok(HookResponse {
            notice: (event == "session_start").then(|| "session ready".to_owned()),
            ..HookResponse::default()
        })
    }
}

fn notification_texts(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Notification { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_session_start_notice_is_shown_on_the_first_turn_only() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("one"), Turn::text("two")]),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            hooks: Some(Arc::new(StartNoticeHooks)),
            ..options()
        },
    );
    let mut first = Vec::new();
    agent
        .run(
            "hello",
            &mut |event| first.push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("first turn");
    let mut second = Vec::new();
    agent
        .run(
            "again",
            &mut |event| second.push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("second turn");
    assert_eq!(notification_texts(&first), ["[hook] session ready"]);
    assert_eq!(notification_texts(&second), Vec::<String>::new());
}

/// Cancels the turn token during its call and reports the call as cancelled.
struct TurnCancellingProvider {
    turn: CancellationToken,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Provider for TurnCancellingProvider {
    async fn complete(
        &self,
        _request: &Request,
        _emit: StreamSink<'_>,
        _control: &dyn OperationControl,
    ) -> ProviderSettlement {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.turn.cancel();
        ProviderSettlement::failed(
            ProviderError::Cancelled,
            1,
            otto_core::model::EffectCertainty::Unknown,
        )
    }
}

#[tokio::test]
async fn a_turn_cancel_during_a_provider_call_is_not_a_step_interrupt() {
    let turn = CancellationToken::new();
    let agent = Agent::new(
        TurnCancellingProvider {
            turn: turn.clone(),
            calls: AtomicUsize::new(0),
        },
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    let mut names = Vec::new();
    let error = agent
        .run(
            "hello",
            &mut |event| {
                // A step interrupt would continue the turn; fail at once
                // instead of looping on the stopped control.
                assert!(
                    !matches!(event, Event::StepInterrupted { .. }),
                    "a turn cancel was handled as a step interrupt"
                );
                names.push(event.name());
            },
            &turn,
        )
        .await
        .expect_err("a turn cancel ends the run");
    assert!(error.is_cancelled(), "{error:?}");
    assert_eq!(agent.provider().calls.load(Ordering::SeqCst), 1);
    assert_eq!(names.last(), Some(&"agent_error"));
}

#[tokio::test]
async fn a_paused_goal_wake_with_an_unanswered_user_message_calls_the_provider() {
    use otto_core::goal::Goal;
    let session = MemorySession::new();
    for (id, role, text) in [
        ("u0", Role::User, "first question"),
        ("a0", Role::Assistant, "first answer"),
        ("u1", Role::User, "question without an answer"),
    ] {
        session
            .append(Message {
                id: id.into(),
                role,
                blocks: vec![Block::text(text)],
                ..Message::default()
            })
            .await
            .expect("append");
    }
    let goal = Goal::new_draft(1, "Verify the export".into(), vec!["Tests pass".into()], 2)
        .expect("draft")
        .activate(None)
        .expect("active")
        .link_child("t1".into())
        .expect("child")
        .pause(String::new())
        .expect("paused");
    assert!(
        session
            .compare_and_set_goal(None, &goal)
            .await
            .expect("store goal")
    );
    let inbox = Arc::new(Inbox::default());
    inbox.push(Notification {
        task_id: "t1".into(),
        kind: Some(NotificationKind::TaskFinished),
        text: "child finished".into(),
        usage: None,
        ..Default::default()
    });
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        session,
        Options {
            mailbox: inbox,
            ..options()
        },
    );
    // The result depends on the goal rules for the answer; only whether the
    // provider was called matters here.
    let _ = agent.run("", &mut |_| {}, &CancellationToken::new()).await;
    let requests = agent.provider().normal_requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0]
            .messages
            .iter()
            .any(|message| message.text() == "question without an answer")
    );
}
