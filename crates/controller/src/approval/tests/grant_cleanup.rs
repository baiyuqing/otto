//! Image steps are validated before the turn starts, and a grant the retry
//! step did not use is discarded when the turn ends.

use super::*;

const IMAGES_REFUSED: &str = "Images cannot be queued or used as steering; wait for the active turn and approvals to finish, then submit again.";

#[tokio::test]
async fn image_steps_are_refused_while_an_approval_is_pending() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let (controller, approvals, request_id) =
        scripted_approval_controller(workspace.path(), sessions.path(), false).await;
    let session_id = controller.info().session_id;
    let before = controller.current_session().messages();
    let image = Block::image("aW1hZ2U=", "image/png");

    for step in [
        Step::Image("describe it", image.clone()),
        Step::Images("describe them", vec![image.clone(), image.clone()]),
    ] {
        let result = controller
            .run_with_approvals(step, &mut |_| {}, &CancellationToken::new(), |_| async {
                ApprovalDecision::Deny
            })
            .await;
        assert!(
            matches!(&result, Err(AgentError::Other(message)) if message == IMAGES_REFUSED),
            "{result:?}"
        );
    }

    assert_eq!(controller.current_session().messages(), before);
    assert_eq!(
        approvals
            .pending_command(&session_id, &request_id)
            .as_deref(),
        Some("git push")
    );
}

#[tokio::test]
async fn an_allowed_grant_the_retry_did_not_use_is_discarded_at_the_end_of_the_turn() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let (controller, approvals, request_id) =
        scripted_approval_controller(workspace.path(), sessions.path(), false).await;
    let session_id = controller.info().session_id;

    let stop = controller
        .run_with_approvals(
            Step::Text("push the branch"),
            &mut |_| {},
            &CancellationToken::new(),
            |request| {
                assert_eq!(request.approval_id, request_id);
                async { ApprovalDecision::Allow }
            },
        )
        .await
        .unwrap();

    assert_eq!(stop, Stop::EndTurn);
    assert!(
        approvals
            .pending_command(&session_id, &request_id)
            .is_none()
    );
    assert!(!approvals.take(&session_id, "git push"));
}

/// Plays a `bash` tool call and then a text reply, twice, so each step ends
/// with one approval request; every later call is a text reply.
struct TwoBashCalls {
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Provider for TwoBashCalls {
    async fn complete(
        &self,
        _: &Request,
        _: StreamSink<'_>,
        _: &dyn OperationControl,
    ) -> ProviderSettlement {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        let message = if call == 0 || call == 2 {
            Message {
                role: Role::Assistant,
                blocks: vec![Block {
                    block_type: BlockType::ToolCall,
                    tool_call_id: format!("call-{call}"),
                    tool_name: "bash".into(),
                    arguments: Some(
                        RawValue::from_string(r#"{"command":"fixture"}"#.into()).unwrap(),
                    ),
                    ..Block::default()
                }],
                finish_reason: Some(FinishReason::ToolCalls),
                ..Message::default()
            }
        } else {
            Message {
                role: Role::Assistant,
                blocks: vec![Block::text("done")],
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

/// A `bash` double whose n-th call creates a new pending request for the
/// n-th command and reports it as approval-required.
struct NewRequestPerCall {
    approvals: Arc<otto_shell_tool::bash::BashApprovals>,
    session_id: String,
    commands: [&'static str; 2],
    calls: AtomicUsize,
    ids: Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl Tool for NewRequestPerCall {
    fn definition(&self) -> otto_core::model::ToolDefinition {
        definition(
            "bash",
            "fixture",
            json!({"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}),
        )
    }

    async fn execute(&self, _: &RawValue, _: &CancellationToken) -> ToolResult {
        let command = self.commands[self.calls.fetch_add(1, Ordering::SeqCst)];
        let id = self.approvals.request(&self.session_id, command);
        self.ids.lock().unwrap().push(id.clone());
        ToolResult::error(format!(
            "approval required\nApprove in Otto: /approve {id}\nCommand: \"{command}\"\nJustification: \"fixture\""
        ))
    }
}

#[tokio::test]
async fn a_second_allowed_request_in_one_turn_keeps_its_own_cleanup() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let (controller, approvals, _) =
        crate::controller_with_approvals(workspace.path(), sessions.path()).await;
    let session_id = controller.info().session_id;
    let ids = Arc::new(Mutex::new(Vec::new()));
    let runner = Runner::scripted_with_tools(
        controller.current_session(),
        Arc::new(TwoBashCalls {
            calls: AtomicUsize::new(0),
        }),
        Arc::new(Tasks::new()),
        vec![Box::new(NewRequestPerCall {
            approvals: Arc::clone(&approvals),
            session_id: session_id.clone(),
            commands: ["git push", "git fetch"],
            calls: AtomicUsize::new(0),
            ids: Arc::clone(&ids),
        })],
    );
    let runtime = initial_runtime(controller.builder());
    let info = controller.builder().runtime_info(&runtime);
    assert!(
        controller
            .replace_runner_if_current(&session_id, runner, info)
            .unwrap()
    );
    let decided = Mutex::new(Vec::new());

    let stop = controller
        .run_with_approvals(
            Step::Text("sync the branch"),
            &mut |_| {},
            &CancellationToken::new(),
            |request| {
                decided
                    .lock()
                    .unwrap()
                    .push((request.approval_id, request.command));
                async { ApprovalDecision::Allow }
            },
        )
        .await
        .unwrap();

    assert_eq!(stop, Stop::EndTurn);
    let ids = ids.lock().unwrap().clone();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert_eq!(
        *decided.lock().unwrap(),
        [
            (ids[0].clone(), "git push".to_string()),
            (ids[1].clone(), "git fetch".to_string()),
        ]
    );
    for id in &ids {
        assert!(approvals.pending_command(&session_id, id).is_none(), "{id}");
    }
    assert_eq!(approvals.pending_count(&session_id), 0);
}
