//! Agent tests: session hook claims, waits, `session_end` and the recall
//! argument scrub of `append_message`.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Waker};

use super::*;
use crate::hooks::{Response as HookResponse, State};

/// Polls `future` once with a no-op waker.
fn poll_once<F: Future>(future: F) -> Poll<F::Output> {
    let mut future = pin!(future);
    future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}

#[derive(Default)]
struct RecordingHooks {
    events: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl crate::hooks::Hooks for RecordingHooks {
    async fn run(
        &self,
        event: &str,
        _data: serde_json::Value,
        _: &dyn OperationControl,
    ) -> Result<HookResponse, String> {
        self.events.lock().expect("events").push(event.into());
        Ok(HookResponse::default())
    }
}

fn hooked_agent(hooks: &Arc<RecordingHooks>) -> Agent<FakeProvider, EchoExecutor, MemorySession> {
    Agent::new(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            hooks: Some(hooks.clone()),
            ..options()
        },
    )
}

#[test]
fn only_the_first_start_claim_succeeds() {
    let state = State::default();
    assert!(state.claim_start());
    assert!(!state.claim_start());
}

#[test]
fn wait_start_returns_the_completed_result() {
    let failed = State::default();
    failed.complete_start(Err("hook exited with status 1".into()));
    assert_eq!(
        poll_once(failed.wait_start()).map(|result| result.map(|_| ())),
        Poll::Ready(Err("hook exited with status 1".to_owned()))
    );

    let unset = State::default();
    unset.start_done.cancel();
    assert_eq!(
        poll_once(unset.wait_start()).map(|result| result.map(|_| ())),
        Poll::Ready(Err("session hook initialization failed".to_owned()))
    );

    let pending = State::default();
    assert!(poll_once(pending.wait_start()).is_pending());
}

#[test]
fn only_the_first_end_claim_succeeds() {
    let hooks = Arc::new(RecordingHooks::default());
    let agent = hooked_agent(&hooks);
    assert!(agent.claim_end_hooks());
    assert!(!agent.claim_end_hooks());
}

#[tokio::test]
async fn wait_end_hooks_completes_only_after_end_hooks() {
    let hooks = Arc::new(RecordingHooks::default());
    let agent = hooked_agent(&hooks);
    assert!(poll_once(agent.wait_end_hooks()).is_pending());
    agent.end_hooks().await;
    assert!(poll_once(agent.wait_end_hooks()).is_ready());
}

#[tokio::test]
async fn session_end_runs_only_after_session_start() {
    let hooks = Arc::new(RecordingHooks::default());
    let never_started = hooked_agent(&hooks);
    never_started.end_hooks().await;
    assert!(hooks.events.lock().expect("events").is_empty());

    let started = hooked_agent(&hooks);
    started
        .start_hooks(&CancellationToken::new())
        .await
        .expect("session_start");
    started.end_hooks().await;
    assert_eq!(
        *hooks.events.lock().expect("events"),
        ["session_start", "session_end"]
    );
}

#[tokio::test]
async fn append_message_clears_only_recall_tool_call_arguments() {
    let agent = Agent::new(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    let call = |id: &str, name: &str| Block {
        block_type: BlockType::ToolCall,
        tool_call_id: id.into(),
        tool_name: name.into(),
        arguments: Some(raw(r#"{"query":"private words"}"#)),
        ..Block::default()
    };
    agent
        .append_message(Message {
            id: "a1".into(),
            role: Role::Assistant,
            blocks: vec![
                call("c1", otto_transcript::recall::TOOL_NAME),
                call("c2", "echo"),
            ],
            ..Message::default()
        })
        .await
        .expect("append");
    agent
        .append_message(Message {
            id: "t1".into(),
            role: Role::Tool,
            blocks: vec![Block {
                block_type: BlockType::ToolResult,
                tool_call_id: "c1".into(),
                tool_name: otto_transcript::recall::TOOL_NAME.into(),
                text: "result".into(),
                ..Block::default()
            }],
            ..Message::default()
        })
        .await
        .expect("append");
    let messages = agent.session().messages();
    let arguments: Vec<_> = messages[0]
        .blocks
        .iter()
        .map(|block| block.arguments.as_ref().map(|raw| raw.get().to_owned()))
        .collect();
    assert_eq!(
        arguments,
        [
            Some("{}".to_owned()),
            Some(r#"{"query":"private words"}"#.to_owned())
        ]
    );
    assert!(messages[1].blocks[0].arguments.is_none());
}
