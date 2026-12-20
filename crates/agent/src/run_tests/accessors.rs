//! Run-loop tests: agent accessors, the context report threshold, request
//! capabilities, message redaction, cache boundaries and the step control.

use super::*;
use crate::overflow::RunDispatchState;
use crate::step_control::StepControl;
use otto_core::budget::{HolderControl, HolderHandle};
use otto_core::model::OperationStopReason;

#[test]
fn provider_operation_kind_names_match_the_provider_call_record_kinds() {
    use crate::ProviderOperationKind;
    use otto_transcript::ProviderCallKind;
    for (kind, record_kind, name) in [
        (
            ProviderOperationKind::Ordinary,
            ProviderCallKind::Ordinary,
            "ordinary",
        ),
        (
            ProviderOperationKind::LocalCompaction,
            ProviderCallKind::LocalCompaction,
            "local_compaction",
        ),
        (
            ProviderOperationKind::RemoteCompaction,
            ProviderCallKind::RemoteCompaction,
            "remote_compaction",
        ),
    ] {
        assert_eq!(kind.name(), name);
        assert_eq!(
            serde_json::to_value(record_kind).expect("kind serializes"),
            serde_json::Value::String(name.into())
        );
    }
}

#[test]
fn quote_go_writes_a_double_quoted_escaped_string() {
    assert_eq!(super::super::quote_go("call-1"), r#""call-1""#);
    assert_eq!(super::super::quote_go("a\"b\\c\n"), r#""a\"b\\c\n""#);
    assert_eq!(super::super::quote_go(""), r#""""#);
}

#[test]
fn the_accessors_return_the_configured_diagnostics_and_steering() {
    let diagnostics: Arc<dyn otto_core::diagnostics::Diagnostics> =
        Arc::new(CapturingDiagnostics::default());
    let steering = Arc::new(crate::steering::Steering::default());
    let agent = Agent::new(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        MemorySession::new(),
        Options {
            diagnostics: Some(Arc::clone(&diagnostics)),
            steering: Arc::clone(&steering),
            ..options()
        },
    );
    let returned = agent.diagnostics().expect("diagnostics configured");
    assert!(Arc::ptr_eq(returned, &diagnostics));
    assert!(Arc::ptr_eq(agent.steering(), &steering));

    let plain = Agent::new(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    assert!(plain.diagnostics().is_none());
}

#[test]
fn the_context_report_threshold_is_zero_when_automatic_compaction_is_off() {
    let report = |auto: bool| {
        Agent::new(
            FakeProvider::new(Vec::new()),
            EchoExecutor::default(),
            MemorySession::new(),
            Options {
                compaction: CompactionSettings {
                    auto,
                    hard_input_window: 4_000,
                    working_window: 1_500,
                    reserve_tokens: 100,
                    keep_recent_tokens: 0,
                },
                ..options()
            },
        )
        .context_report()
    };
    let off = report(false);
    assert_eq!(off.compaction_threshold, 0);
    assert_eq!(off.context_window, 4_000);
    // With compaction on, the threshold is the working window minus the reserve.
    assert_eq!(report(true).compaction_threshold, 1_400);
}

#[test]
fn current_capabilities_carry_the_version_only_when_one_is_configured() {
    let capabilities = |version: &str| {
        Agent::new(
            FakeProvider::new(Vec::new()),
            EchoExecutor::default(),
            MemorySession::new(),
            Options {
                version: version.into(),
                ..options()
            },
        )
        .current_capabilities()
    };
    let versioned = capabilities("1.2.3");
    assert_eq!(versioned.version.as_deref(), Some("1.2.3"));
    assert_eq!(versioned.tools, ["echo"]);
    assert_eq!(capabilities("").version, None);
}

#[test]
fn redact_message_redacts_tool_call_arguments() {
    const SECRET: &str = "sk-live-abcdef";
    let agent = Agent::with_redactor(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
        Redactor::new(&[SECRET.to_owned()]),
    );
    let marker = agent.redactor.redact_string(SECRET);
    assert!(!marker.is_empty() && !marker.contains(SECRET));
    let message = Message {
        role: Role::Assistant,
        blocks: vec![Block {
            block_type: BlockType::ToolCall,
            tool_call_id: "call-1".into(),
            tool_name: "echo".into(),
            arguments: Some(raw(&format!(r#"{{"token":"{SECRET}"}}"#))),
            ..Block::default()
        }],
        ..Message::default()
    };
    let redacted = agent.redact_message(&message);
    let arguments: serde_json::Value = serde_json::from_str(
        redacted.blocks[0]
            .arguments
            .as_ref()
            .expect("arguments kept")
            .get(),
    )
    .expect("arguments JSON");
    assert_eq!(arguments, serde_json::json!({ "token": marker }));
}

/// An executor that also offers `manage_goal`, so requests carry the goal snapshot.
struct GoalToolExecutor;

#[async_trait::async_trait]
impl ToolExecutor for GoalToolExecutor {
    fn definitions(&self) -> Vec<ToolDefinition> {
        vec![ToolDefinition {
            name: "manage_goal".into(),
            description: "manages the goal".into(),
            parameters: Some(raw(r#"{"type":"object"}"#)),
        }]
    }

    async fn execute(
        &self,
        call: otto_core::tool::ToolCall<'_>,
        _control: &dyn OperationControl,
    ) -> otto_core::tool::ToolExecution {
        otto_core::tool::ToolExecution::completed(ToolResult::unknown_tool(call.name))
    }
}

#[tokio::test]
async fn cache_boundaries_never_name_the_empty_prefix() {
    let session = MemorySession::new();
    let agent = Agent::new(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        session,
        options(),
    );
    let boundaries = |agent: &Agent<FakeProvider, EchoExecutor, MemorySession>| {
        agent
            .build_normal_provider_request(&RunDispatchState::default(), "")
            .request
            .cache_boundaries
    };
    for (index, role) in [Role::User, Role::Assistant, Role::User]
        .into_iter()
        .enumerate()
    {
        agent
            .session()
            .append(Message {
                id: format!("m{index}"),
                role,
                blocks: vec![Block::text(format!("text {index}"))],
                ..Message::default()
            })
            .await
            .expect("append");
        if index == 0 {
            // The only user message starts the request: no prefix precedes it.
            assert_eq!(boundaries(&agent), Vec::<usize>::new());
        }
    }
    // The prefix before the second user message recurs; the empty prefix
    // before the first one is not a boundary.
    assert_eq!(boundaries(&agent), [2]);
}

#[tokio::test]
async fn a_goal_snapshot_in_an_empty_request_adds_no_cache_boundary() {
    use otto_core::goal::Goal;
    let session = MemorySession::new();
    let goal = Goal::new_draft(1, "Ship the export".into(), vec!["Tests pass".into()], 2)
        .expect("draft")
        .activate(None)
        .expect("active");
    assert!(
        session
            .compare_and_set_goal(None, &goal)
            .await
            .expect("store goal")
    );
    let agent = Agent::new(
        FakeProvider::new(Vec::new()),
        GoalToolExecutor,
        session,
        options(),
    );
    let request = agent
        .build_normal_provider_request(&RunDispatchState::default(), "")
        .request;
    assert_eq!(request.messages.len(), 1);
    assert_eq!(request.messages[0].context_type, "goal_snapshot");
    assert_eq!(request.cache_boundaries, Vec::<usize>::new());
}

#[derive(Debug)]
struct NoPauses;

impl HolderControl for NoPauses {
    fn begin_pause(&self) {}
    fn end_pause(&self) {}
}

/// A parent control with a fixed remaining budget and stop reason.
struct FixedControl {
    token: CancellationToken,
    remaining: Option<std::time::Duration>,
    stop: Option<OperationStopReason>,
}

impl OperationControl for FixedControl {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.token
    }

    fn remaining(&self) -> Option<std::time::Duration> {
        self.remaining
    }

    fn stop_reason(&self) -> Option<OperationStopReason> {
        self.stop
    }
}

#[test]
fn a_step_control_reports_the_parent_deadline_and_stop_reason() {
    let stopped = FixedControl {
        token: CancellationToken::new(),
        remaining: Some(std::time::Duration::from_secs(7)),
        stop: Some(OperationStopReason::Shutdown),
    };
    let step = StepControl::new(&stopped, HolderHandle::new(Arc::new(NoPauses)));
    assert_eq!(step.remaining(), Some(std::time::Duration::from_secs(7)));
    assert_eq!(step.stop_reason(), Some(OperationStopReason::Shutdown));

    let running = FixedControl {
        token: CancellationToken::new(),
        remaining: None,
        stop: None,
    };
    let step = StepControl::new(&running, HolderHandle::new(Arc::new(NoPauses)));
    assert_eq!(step.remaining(), None);
    assert_eq!(step.stop_reason(), None);
}
