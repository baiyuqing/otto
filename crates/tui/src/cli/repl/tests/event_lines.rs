//! The exact lines `render_event` writes for approval, compaction, warning
//! and tool-result events.

use super::*;

fn decided(transport: &str) -> otto_core::approval::Request {
    otto_core::approval::Request {
        options: vec![],
        schema_version: 1,
        id: "a1".into(),
        revision: 2,
        kind: otto_core::approval::Kind::Confirmation,
        authority: otto_core::approval::Authority::Consent,
        scope: otto_core::approval::Scope {
            workspace: "/work".into(),
            session_id: "session".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
        presentation_origin: String::new(),
        subject: otto_core::approval::Subject {
            tool_call_id: String::new(),
            source: "test".into(),
            id: "a1".into(),
            version: "1".into(),
            details: "details".into(),
        },
        title: "Confirm".into(),
        reason: String::new(),
        persistent: false,
        blocking: true,
        created_at: 1,
        expires_at: None,
        state: otto_core::approval::State::Approved,
        decision: Some(otto_core::approval::Decision {
            option_id: String::new(),
            feedback: String::new(),
            actor: "policy".into(),
            transport: transport.into(),
            decided_at: 2,
        }),
        application: otto_core::approval::ApplicationState::NotRequired,
        application_error: String::new(),
        review: None,
    }
}

fn render(event: &Event) -> (String, String, bool) {
    let mut stdout = Buffer::default();
    let mut stderr = Buffer::default();
    let error = render_event(&mut stdout, &mut stderr, event);
    (stdout.text(), stderr.text(), error)
}

fn finished(tool_name: &str, content: &str, is_error: bool, outcome: OperationOutcome) -> Event {
    Event::ToolCallFinished {
        operation_id: operation_id(),
        attempt: 1,
        tool_name: tool_name.to_string(),
        tool_call_id: "call-1".to_string(),
        result: ToolResult {
            content: content.to_string(),
            is_error,
            ..ToolResult::default()
        },
        outcome,
    }
}

#[test]
fn an_automatic_decision_is_announced_before_the_approval_line() {
    let event = Event::ApprovalChanged {
        request: Box::new(decided("auto-mode")),
    };
    assert_eq!(
        render(&event),
        (
            "[AUTO] Approval a1 automatically approved; application NotRequired\n\n[approval] Confirm (a1) Approved\ndetails\n"
                .to_string(),
            String::new(),
            false
        )
    );
}

#[test]
fn a_user_decision_prints_only_the_approval_line() {
    let event = Event::ApprovalChanged {
        request: Box::new(decided("repl")),
    };
    assert_eq!(
        render(&event),
        (
            "\n[approval] Confirm (a1) Approved\ndetails\n".to_string(),
            String::new(),
            false
        )
    );
}

#[test]
fn a_compaction_event_prints_its_line() {
    let event = Event::CompactionCompleted {
        compaction: CompactionResult {
            noop: true,
            ..CompactionResult::default()
        },
    };
    assert_eq!(
        render(&event),
        ("\n[context] no-op\n".to_string(), String::new(), false)
    );
}

#[test]
fn compaction_and_memory_warnings_go_to_stderr() {
    for (event, line) in [
        (
            Event::CompactionWarning {
                message: "compaction skipped".into(),
            },
            "compaction skipped\n",
        ),
        (
            Event::MemoryWarning {
                message: "recall skipped".into(),
            },
            "recall skipped\n",
        ),
    ] {
        assert_eq!(render(&event), (String::new(), line.to_string(), false));
    }
}

#[test]
fn a_completed_tool_with_an_error_result_is_labelled_as_failed() {
    let (stdout, _, _) = render(&finished(
        "read",
        "no such file",
        true,
        completed(OperationDisposition::Error),
    ));
    assert_eq!(
        stdout,
        "[tool result] Failed with a known result (operation op_test): no such file\n"
    );
}

/// Only a failed `bash` call carries approval lines; another tool's error or
/// a successful `bash` output prints only its first line.
#[test]
fn approval_lines_follow_only_a_failed_bash_result() {
    let content =
        "first line\nApprove in Otto: /approve x\nCommand: \"ls\"\nJustification: \"look\"";
    let (stdout, _, _) = render(&finished(
        "bash",
        content,
        false,
        completed(OperationDisposition::Succeeded),
    ));
    assert_eq!(
        stdout,
        "[tool result] Completed (operation op_test): first line\n"
    );
    let (stdout, _, _) = render(&finished(
        "read",
        content,
        true,
        completed(OperationDisposition::Error),
    ));
    assert_eq!(
        stdout,
        "[tool result] Failed with a known result (operation op_test): first line\n"
    );
}
