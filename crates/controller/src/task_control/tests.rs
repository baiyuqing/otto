use super::*;
use crate::Controller;
use otto_assembly::builder::Runner;
use otto_assembly::fixtures::{builder, initial_runtime};
use otto_core::{
    model::{Block, BlockType, FinishReason, Message, Role},
    operation::OperationControl,
    provider::{Provider, ProviderSettlement, Request, Response, StreamSink},
};
use otto_subagent::tasks::Tasks;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::oneshot;

#[derive(Clone, Copy)]
enum Choice {
    Steer,
    SteerFinalFailure,
    Queue,
    Reply,
}

struct ControlProvider {
    choice: Choice,
    fail_final: bool,
    main_calls: AtomicUsize,
    control_calls: AtomicUsize,
    started: Mutex<Option<oneshot::Sender<()>>>,
    release: Mutex<Option<oneshot::Receiver<()>>>,
}

#[async_trait::async_trait]
impl Provider for ControlProvider {
    async fn complete(
        &self,
        request: &Request,
        _: StreamSink<'_>,
        _: &dyn OperationControl,
    ) -> ProviderSettlement {
        let message = if request.system_prompt.starts_with("You are Otto routing") {
            let mut names: Vec<_> = request
                .tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect();
            names.sort();
            assert_eq!(names, ["task_queue", "task_reply", "task_steer"]);
            let input = request
                .messages
                .iter()
                .map(|message| message.text())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(input.contains("original task"), "{input}");
            assert!(input.contains("progress?"), "{input}");
            let control_call = self.control_calls.fetch_add(1, Ordering::SeqCst);
            if control_call > 0 && self.fail_final {
                return ProviderSettlement::failed(
                    otto_core::provider::ProviderError::Other("fixture failure".into()),
                    1,
                    otto_core::model::EffectCertainty::NotStarted,
                );
            }
            if control_call == 0 {
                let (name, args) = match self.choice {
                    Choice::Steer | Choice::SteerFinalFailure => ("task_steer", "{}"),
                    Choice::Queue => ("task_queue", "{}"),
                    Choice::Reply => ("task_reply", "{}"),
                };
                Message {
                    role: Role::Assistant,
                    blocks: vec![Block {
                        block_type: BlockType::ToolCall,
                        tool_call_id: "route-1".into(),
                        tool_name: name.into(),
                        arguments: Some(
                            serde_json::value::RawValue::from_string(args.into()).unwrap(),
                        ),
                        ..Block::default()
                    }],
                    finish_reason: Some(FinishReason::ToolCalls),
                    ..Message::default()
                }
            } else {
                Message {
                    role: Role::Assistant,
                    blocks: vec![Block::text("read-only answer")],
                    finish_reason: Some(FinishReason::Stop),
                    ..Message::default()
                }
            }
        } else {
            let call = self.main_calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                self.started
                    .lock()
                    .unwrap()
                    .take()
                    .expect("main request start signal")
                    .send(())
                    .unwrap();
                let release = self
                    .release
                    .lock()
                    .unwrap()
                    .take()
                    .expect("main request gate");
                release.await.unwrap();
            }
            if call > 0 && matches!(self.choice, Choice::Steer | Choice::SteerFinalFailure) {
                assert!(
                    request.messages.iter().any(|message| {
                        message.role == Role::User && message.text() == "progress?"
                    }),
                    "steering was not appended as the original user message"
                );
            }
            Message {
                role: Role::Assistant,
                blocks: vec![Block::text("task result")],
                finish_reason: Some(FinishReason::Stop),
                ..Message::default()
            }
        };
        ProviderSettlement::succeeded(
            Response {
                message,
                ..Response::default()
            },
            1,
        )
    }
}

#[tokio::test]
async fn natural_control_uses_only_routing_tools_and_preserves_original_user_text() {
    for choice in [
        Choice::Steer,
        Choice::SteerFinalFailure,
        Choice::Queue,
        Choice::Reply,
    ] {
        let workspace = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        let builder = builder(workspace.path(), sessions.path());
        let runtime = initial_runtime(&builder);
        let session = builder.create_session(&runtime).unwrap();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let provider = Arc::new(ControlProvider {
            choice,
            fail_final: matches!(choice, Choice::SteerFinalFailure),
            main_calls: AtomicUsize::new(0),
            control_calls: AtomicUsize::new(0),
            started: Mutex::new(Some(started_tx)),
            release: Mutex::new(Some(release_rx)),
        });
        let runner = Runner::scripted(
            session.clone(),
            Arc::clone(&provider) as Arc<dyn Provider + Send + Sync>,
            Arc::new(Tasks::new()),
        );
        let info = builder.runtime_info(&runtime);
        let controller = Arc::new(Controller::new(
            builder,
            true,
            session.clone(),
            runner,
            info,
        ));
        let active = Arc::clone(&controller);
        let turn = tokio::spawn(async move {
            let mut discard = |_| {};
            active
                .prompt("original task", &mut discard, &CancellationToken::new())
                .await
        });
        started_rx.await.unwrap();
        let reply = controller
            .control_message_with_channel("progress?", None, &CancellationToken::new())
            .await
            .unwrap()
            .expect("active control dialogue");
        match choice {
            Choice::Steer | Choice::SteerFinalFailure => {
                assert!(!reply.queued);
                assert!(reply.text.contains("Guidance accepted"));
            }
            Choice::Queue => {
                assert!(reply.queued);
                assert!(reply.text.contains("original message"));
            }
            Choice::Reply => {
                assert!(!reply.queued);
                assert_eq!(reply.text, "read-only answer");
            }
        }
        release_tx.send(()).unwrap();
        turn.await.unwrap().unwrap();
        let users: Vec<_> = session
            .messages()
            .into_iter()
            .filter(|message| message.role == Role::User)
            .map(|message| message.text())
            .collect();
        assert_eq!(users.first().map(String::as_str), Some("original task"));
        assert_eq!(
            users.iter().any(|message| message == "progress?"),
            matches!(choice, Choice::Steer | Choice::SteerFinalFailure),
            "{users:?}"
        );
    }
}

/// A routing provider that records the JSON input of each control dialogue,
/// chooses `task_reply`, and then answers with `answer`.
struct InputRecordingProvider {
    answer: &'static str,
    inputs: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Provider for InputRecordingProvider {
    async fn complete(
        &self,
        request: &Request,
        _: StreamSink<'_>,
        _: &dyn OperationControl,
    ) -> ProviderSettlement {
        assert!(request.system_prompt.starts_with("You are Otto routing"));
        let message = if request
            .messages
            .iter()
            .any(|message| message.role == Role::Tool)
        {
            Message {
                role: Role::Assistant,
                blocks: vec![Block::text(self.answer)],
                finish_reason: Some(FinishReason::Stop),
                ..Message::default()
            }
        } else {
            let first = request.messages.first().expect("control input").text();
            self.inputs.lock().unwrap().push(first);
            Message {
                role: Role::Assistant,
                blocks: vec![Block {
                    block_type: BlockType::ToolCall,
                    tool_call_id: "route-1".into(),
                    tool_name: "task_reply".into(),
                    arguments: Some(serde_json::value::RawValue::from_string("{}".into()).unwrap()),
                    ..Block::default()
                }],
                finish_reason: Some(FinishReason::ToolCalls),
                ..Message::default()
            }
        };
        ProviderSettlement::succeeded(
            Response {
                message,
                ..Response::default()
            },
            1,
        )
    }
}

fn text_message(role: Role, text: &str) -> Message {
    Message {
        finish_reason: (role == Role::Assistant).then_some(FinishReason::Stop),
        role,
        blocks: vec![Block::text(text)],
        created_at: chrono::DateTime::from_timestamp(1_793_750_400, 0).unwrap(),
        ..Message::default()
    }
}

/// A controller over a scripted runner whose session holds four user
/// messages and four assistant messages.
async fn routing_controller(
    workspace: &std::path::Path,
    sessions: &std::path::Path,
    provider: Arc<InputRecordingProvider>,
) -> Controller {
    let builder = builder(workspace, sessions);
    let runtime = initial_runtime(&builder);
    let session = builder.create_session(&runtime).unwrap();
    for (role, text) in [
        (Role::User, "u1"),
        (Role::Assistant, "a1"),
        (Role::User, "u2"),
        (Role::Assistant, "a2"),
        (Role::User, "u3"),
        (Role::Assistant, "a3"),
        (Role::User, "u4"),
        (Role::Assistant, "a4"),
    ] {
        session.append(text_message(role, text)).await.unwrap();
    }
    let runner = Runner::scripted(
        session.clone(),
        provider as Arc<dyn Provider + Send + Sync>,
        Arc::new(Tasks::new()),
    );
    let info = builder.runtime_info(&runtime);
    Controller::new(builder, true, session, runner, info)
}

async fn route(controller: &Controller, text: &str) -> Result<Option<ControlReply>, String> {
    let runner = controller.runner().unwrap();
    control_message(
        controller,
        &runner,
        ControlMessage {
            text,
            channel: None,
            ticket: 0,
            input_id: Some("input-1"),
            provenance: None,
            cancel: &CancellationToken::new(),
        },
    )
    .await
}

/// The control input carries the last three user messages and the last three
/// assistant or tool messages, oldest first. Without an
/// active task, the current and original task are the latest user message.
#[tokio::test]
async fn control_input_without_an_active_task_uses_the_latest_user_message() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let provider = Arc::new(InputRecordingProvider {
        answer: "read-only answer",
        inputs: Mutex::new(Vec::new()),
    });
    let controller =
        routing_controller(workspace.path(), sessions.path(), Arc::clone(&provider)).await;

    let reply = route(&controller, "progress?")
        .await
        .unwrap()
        .expect("reply");
    assert_eq!(reply.text, "read-only answer");
    assert!(!reply.queued);
    assert_eq!(reply.input_id.as_deref(), Some("input-1"));

    let inputs = provider.inputs.lock().unwrap().clone();
    assert_eq!(inputs.len(), 1);
    let input: serde_json::Value = serde_json::from_str(&inputs[0]).unwrap();
    assert_eq!(
        input,
        serde_json::json!({
            "original_task": "u4",
            "current_task": "u4",
            "recent_user_messages": ["u2", "u3", "u4"],
            "recent_progress": ["a2", "a3", "a4"],
            "original_user_message": "progress?",
        })
    );
}

/// An active task's original and current (steered) task text take
/// precedence over the latest user message.
#[tokio::test]
async fn control_input_with_an_active_task_uses_its_original_and_current_task() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let provider = Arc::new(InputRecordingProvider {
        answer: "read-only answer",
        inputs: Mutex::new(Vec::new()),
    });
    let controller =
        routing_controller(workspace.path(), sessions.path(), Arc::clone(&provider)).await;
    let runner = controller.runner().unwrap();
    let session_id = runner.session().header().id.clone();
    let run = runner
        .task_control()
        .begin(&session_id, "original goal")
        .unwrap();
    run.set_current_task("steered goal");

    route(&controller, "progress?")
        .await
        .unwrap()
        .expect("reply");
    let inputs = provider.inputs.lock().unwrap().clone();
    let input: serde_json::Value = serde_json::from_str(&inputs[0]).unwrap();
    assert_eq!(input["original_task"], "original goal");
    assert_eq!(input["current_task"], "steered goal");
    drop(run);
}

/// A `task_reply` route whose answer is only whitespace is not an answer.
#[tokio::test]
async fn a_whitespace_only_reply_is_not_accepted() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let provider = Arc::new(InputRecordingProvider {
        answer: "  \n ",
        inputs: Mutex::new(Vec::new()),
    });
    let controller = routing_controller(workspace.path(), sessions.path(), provider).await;

    assert_eq!(
        route(&controller, "progress?")
            .await
            .expect_err("blank answer"),
        "the control dialogue did not choose a routing action; the message was not accepted"
    );
}
