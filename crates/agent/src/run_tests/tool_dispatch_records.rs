//! Run-loop tests: the messages and records tool dispatch, notification
//! delivery and steering delivery write.

use super::*;
use otto_core::inbox::Notification;
use otto_core::model::{
    EffectCertainty, InputProvenance, InputSource, OperationDisposition, OperationOutcome,
};
use otto_core::tool::ToolExecution;

/// A `before_tool` hook that answers with the configured arguments.
struct ArgumentsHook {
    arguments: serde_json::Value,
}

#[async_trait::async_trait]
impl crate::hooks::Hooks for ArgumentsHook {
    async fn run(
        &self,
        event: &str,
        _data: serde_json::Value,
        _: &dyn OperationControl,
    ) -> Result<crate::hooks::Response, String> {
        Ok(crate::hooks::Response {
            arguments: (event == "before_tool").then(|| self.arguments.clone()),
            ..Default::default()
        })
    }
}

/// The `otto.hook.arguments` records of one hooked tool call, and the
/// operation id the call ran under.
async fn hook_argument_audits(arguments: serde_json::Value) -> (Vec<serde_json::Value>, String) {
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::tool_call("c1", r#"{"value":1}"#),
            Turn::text("done"),
        ]),
        EchoExecutor::default(),
        TurnRecordingSession::default(),
        Options {
            hooks: Some(Arc::new(ArgumentsHook { arguments })),
            ..options()
        },
    );
    let mut operation_id = String::new();
    agent
        .run(
            "go",
            &mut |event| {
                if let Event::ToolCallStarted {
                    operation_id: id, ..
                } = event
                {
                    operation_id = id.as_str().to_owned();
                }
            },
            &CancellationToken::new(),
        )
        .await
        .expect("run");
    let audits = agent
        .session()
        .customs
        .lock()
        .expect("customs")
        .iter()
        .filter(|(custom_type, _)| custom_type == "otto.hook.arguments")
        .map(|(_, data)| serde_json::from_str(data).expect("audit JSON"))
        .collect();
    (audits, operation_id)
}

#[tokio::test]
async fn hook_arguments_are_audited_only_when_they_differ_from_the_call() {
    let (unchanged, _) = hook_argument_audits(serde_json::json!({"value": 1})).await;
    assert_eq!(unchanged, Vec::<serde_json::Value>::new());
    let (changed, operation_id) = hook_argument_audits(serde_json::json!({"value": 2})).await;
    assert!(operation_id.starts_with("op_"), "{operation_id}");
    assert_eq!(
        changed,
        vec![serde_json::json!({
            "version": 1,
            "tool": "echo",
            "tool_call_id": "c1",
            "operation_id": operation_id,
            "arguments": {"value": 2}
        })]
    );
}

/// An `edit` tool whose result is never an error; its outcome is `Error`
/// unless `succeeded` is set.
struct FailedOutcomeEdit {
    yields: bool,
    succeeded: bool,
}

#[async_trait::async_trait]
impl ToolExecutor for FailedOutcomeEdit {
    fn definitions(&self) -> Vec<ToolDefinition> {
        vec![ToolDefinition {
            name: "edit".into(),
            description: "edits a file".into(),
            parameters: Some(raw(r#"{"type":"object"}"#)),
        }]
    }

    fn yields_turn(&self, _name: &str, _execution: &ToolExecution) -> bool {
        self.yields
    }

    async fn execute(
        &self,
        _call: otto_core::tool::ToolCall<'_>,
        _control: &dyn OperationControl,
    ) -> ToolExecution {
        ToolExecution {
            result: ToolResult {
                content: "edited".into(),
                persisted: None,
                is_error: false,
                outcome_override: None,
            },
            outcome: OperationOutcome {
                disposition: if self.succeeded {
                    OperationDisposition::Succeeded
                } else {
                    OperationDisposition::Error
                },
                effect_certainty: EffectCertainty::Completed,
                stop_reason: None,
            },
        }
    }
}

fn edit_call(call_id: &str, old_text: &str) -> Turn {
    Turn::named_tool_call(
        "edit",
        call_id,
        &format!(r#"{{"path":"notes.txt","old_text":"{old_text}","new_text":"y"}}"#),
    )
}

async fn edit_results(succeeded: bool) -> Vec<String> {
    let agent = Agent::new(
        FakeProvider::new(vec![
            edit_call("c1", "a"),
            edit_call("c2", "b"),
            edit_call("c3", "c"),
            Turn::text("done"),
        ]),
        FailedOutcomeEdit {
            yields: false,
            succeeded,
        },
        MemorySession::new(),
        options(),
    );
    agent
        .run("edit", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    agent
        .session()
        .messages()
        .iter()
        .filter(|message| message.role == Role::Tool)
        .map(|message| message.blocks[0].text.clone())
        .collect()
}

#[tokio::test]
async fn a_failed_outcome_gets_no_batching_advice() {
    assert_eq!(edit_results(false).await, ["edited", "edited", "edited"]);
    // The third single replacement of a succeeded edit gets the advice.
    let succeeded = edit_results(true).await;
    assert_eq!(succeeded[..2], ["edited", "edited"]);
    assert!(
        succeeded[2].starts_with("edited\nBatching advice: "),
        "{}",
        succeeded[2]
    );
}

/// The number of ordinary provider requests of a turn with one yielding edit.
async fn yielding_turn_requests(succeeded: bool) -> usize {
    let agent = Agent::new(
        FakeProvider::new(vec![edit_call("c1", "a"), Turn::text("done")]),
        FailedOutcomeEdit {
            yields: true,
            succeeded,
        },
        MemorySession::new(),
        options(),
    );
    agent
        .run("edit", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    agent.provider().normal_requests().len()
}

#[tokio::test]
async fn a_failed_outcome_keeps_a_yielding_tool_from_ending_the_turn() {
    assert_eq!(yielding_turn_requests(false).await, 2);
    assert_eq!(yielding_turn_requests(true).await, 1);
}

#[tokio::test]
async fn the_stored_tool_result_message_gets_a_generated_id() {
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::tool_call("c1", r#"{"value":1}"#),
            Turn::text("done"),
        ]),
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    agent
        .run("go", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("run");
    let messages = agent.session().messages();
    let tool = messages
        .iter()
        .find(|message| message.role == Role::Tool)
        .expect("tool result message");
    assert!(tool.id.starts_with("id-"), "{:?}", tool.id);
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.id == tool.id)
            .count(),
        1
    );
}

fn counting_ids(prefix: &'static str) -> Box<dyn Fn() -> String + Send + Sync> {
    let counter = AtomicUsize::new(0);
    Box::new(move || format!("{prefix}-{}", counter.fetch_add(1, Ordering::SeqCst)))
}

fn later_clock() -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp(1_700_000_123, 0).expect("in range")
}

fn delivery_agent() -> Agent<FakeProvider, EchoExecutor, MemorySession> {
    Agent::new(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            new_id: counting_ids("msg"),
            now: Box::new(later_clock),
            ..options()
        },
    )
}

fn notification_input_ids(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Notification { input_id, .. } => Some(input_id.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn delivered_notifications_keep_id_time_usage_and_provenance() {
    let agent = delivery_agent();
    let usage = Usage {
        input_tokens: 3,
        output_tokens: 4,
        ..Usage::default()
    };
    let provenance = InputProvenance::local(InputSource::Tui);
    agent
        .mailbox()
        .enqueue(Notification {
            task_id: "t1".into(),
            kind: Some(NotificationKind::TaskFinished),
            text: "task done".into(),
            usage: Some(usage),
            input_provenance: Some(provenance),
            ..Notification::default()
        })
        .expect("enqueue");
    agent
        .mailbox()
        .enqueue(Notification {
            kind: Some(NotificationKind::Message),
            text: "from parent".into(),
            id: "note-1".into(),
            ..Notification::default()
        })
        .expect("enqueue");
    let mut events = Vec::new();
    agent
        .deliver_notifications(&mut |event| events.push(event))
        .await
        .expect("deliver");

    let messages = agent.session().messages();
    let delivered: Vec<_> = messages
        .iter()
        .map(|message| {
            (
                message.id.as_str(),
                message.created_at,
                message.usage,
                message.input_provenance,
                message.input_id.as_str(),
            )
        })
        .collect();
    assert_eq!(
        delivered,
        vec![
            ("msg-0", later_clock(), Some(usage), Some(provenance), ""),
            ("msg-1", later_clock(), None, None, "note-1"),
        ]
    );
    assert_eq!(notification_input_ids(&events), ["", "note-1"]);

    // The same id again is acknowledged without a message or an event.
    agent
        .mailbox()
        .enqueue(Notification {
            kind: Some(NotificationKind::Message),
            text: "from parent".into(),
            id: "note-1".into(),
            ..Notification::default()
        })
        .expect("enqueue");
    let mut repeated = Vec::new();
    agent
        .deliver_notifications(&mut |event| repeated.push(event))
        .await
        .expect("deliver again");
    assert_eq!(agent.session().messages().len(), 2);
    assert!(notification_input_ids(&repeated).is_empty());
    assert!(agent.mailbox().queued().is_empty());
}

fn guidance(id: u64, text: &str, input_id: &str) -> crate::steering::Message {
    crate::steering::Message {
        id,
        text: text.into(),
        status: crate::steering::Status::Queued,
        input_id: input_id.into(),
        input_provenance: Some(InputProvenance::local(InputSource::Tui)),
    }
}

#[tokio::test]
async fn appended_steering_keeps_id_time_and_provenance_and_is_reported() {
    let agent = delivery_agent();
    let mut events = Vec::new();
    agent
        .append_steering(
            vec![
                guidance(1, "first", ""),
                guidance(2, "second", "steer:t1:2"),
            ],
            &mut |event| events.push(event),
        )
        .await
        .expect("append steering");

    let provenance = Some(InputProvenance::local(InputSource::Tui));
    let stored: Vec<_> = agent
        .session()
        .messages()
        .iter()
        .map(|message| {
            (
                message.id.clone(),
                message.role.clone(),
                message.text(),
                message.created_at,
                message.input_provenance,
            )
        })
        .collect();
    assert_eq!(
        stored,
        vec![
            (
                "msg-0".to_owned(),
                Role::User,
                "first".to_owned(),
                later_clock(),
                provenance
            ),
            (
                "msg-1".to_owned(),
                Role::User,
                "second".to_owned(),
                later_clock(),
                provenance
            ),
        ]
    );
    assert_eq!(notification_input_ids(&events), ["", "steer:t1:2"]);

    // Guidance whose input id is already stored is not reported again.
    let mut repeated = Vec::new();
    agent
        .append_steering(vec![guidance(3, "second", "steer:t1:2")], &mut |event| {
            repeated.push(event)
        })
        .await
        .expect("append steering again");
    assert_eq!(agent.session().messages().len(), 2);
    assert!(notification_input_ids(&repeated).is_empty());
}
