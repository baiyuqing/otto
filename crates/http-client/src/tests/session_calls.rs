//! Tests for the session info fields, session listing and local commands.

use otto_core::approval::{ApprovalMode, ApprovalPolicy, ApprovalReviewer, ApprovalSettings};
use otto_transcript::local_command::{LocalCommandReceipt, LocalCommandStatus};
use otto_transcript::plan::{PlanStatus, PlanStep};

use super::*;

/// The fields of the documented `GET /v1/sessions/{id}` object that
/// `session_maps_the_wire_into_info` leaves out reach `Info` unchanged:
/// `workspace`, the `off` and `allowed` sandbox strings, the approval
/// state, `forked_from`, `plan` and `local_commands`.
#[tokio::test]
async fn session_keeps_workspace_sandbox_approval_fork_plan_and_receipts() {
    let body = json!({
        "id": "s1", "workspace": "/w",
        "sandbox": { "mode": "off", "network": "allowed", "bash_available": true },
        "auto_mode": true, "approval_mode": "yolo",
        "approval_settings": { "policy": "on_request", "reviewer": "bypass", "revision": 5 },
        "turn": null,
        "forked_from": { "session_id": "src", "entry_id": "00000003" },
        "plan": [{ "text": "read the code", "status": "in_progress" }],
        "local_commands": [{
            "id": "lc1", "command": "remember", "parameters": "use tabs",
            "status": "success", "summary": "saved one memory", "output": "Remembered.",
            "created_at": "2026-12-01T10:00:00Z", "after_messages": 2
        }]
    })
    .to_string();
    let (client, seen, _dir) = stub(move |_, _| json_body(StatusCode::OK, &body));
    let info = client.session("s1").await.unwrap();
    assert_eq!(request(&seen, 0).0, "GET /v1/sessions/s1");
    assert_eq!(info.workspace, "/w");
    assert_eq!(info.sandbox.mode, SandboxMode::Off);
    assert_eq!(info.sandbox.network, SandboxNetwork::Allowed);
    assert_eq!(info.approval_mode, ApprovalMode::Yolo);
    assert_eq!(
        info.approval_settings,
        ApprovalSettings {
            policy: ApprovalPolicy::OnRequest,
            reviewer: ApprovalReviewer::Bypass,
            revision: 5,
        }
    );
    assert_eq!(
        info.forked_from,
        Some(otto_controller::ForkedFrom {
            session_id: "src".into(),
            entry_id: Some("00000003".into()),
        })
    );
    assert_eq!(
        info.plan,
        [PlanStep {
            text: "read the code".into(),
            status: PlanStatus::InProgress,
        }]
    );
    assert_eq!(
        info.local_commands,
        [LocalCommandReceipt {
            id: "lc1".into(),
            command: "remember".into(),
            parameters: "use tabs".into(),
            status: LocalCommandStatus::Success,
            summary: "saved one memory".into(),
            output: "Remembered.".into(),
            created_at: "2026-12-01T10:00:00Z".into(),
            after_messages: 2,
        }]
    );
}

/// A server older than `approval_settings` sends `approval_mode` or only
/// `auto_mode`; the settings then follow from the mode, and the mode from
/// the boolean.
#[tokio::test]
async fn session_derives_approval_state_from_older_fields() {
    let (client, _seen, _dir) = stub(|_, target| {
        let body = if target.ends_with("/manual") {
            r#"{"id":"manual","auto_mode":false,"approval_mode":"manual"}"#
        } else {
            r#"{"id":"legacy","auto_mode":false}"#
        };
        json_body(StatusCode::OK, body)
    });
    let manual = ApprovalSettings {
        policy: ApprovalPolicy::OnRequest,
        reviewer: ApprovalReviewer::User,
        revision: 1,
    };
    for id in ["manual", "legacy"] {
        let info = client.session(id).await.unwrap();
        assert_eq!(info.approval_mode, ApprovalMode::Manual, "{id}");
        assert_eq!(info.approval_settings, manual, "{id}");
        assert_eq!(info.forked_from, None, "{id}");
        assert!(
            info.plan.is_empty() && info.local_commands.is_empty(),
            "{id}"
        );
    }
}

#[tokio::test]
async fn list_sessions_sends_the_workspace_and_decodes_every_row() {
    let (client, seen, _dir) = stub(|_, _| {
        json_body(
            StatusCode::OK,
            concat!(
                r#"{"sessions":[{"id":"s1","name":"dev","workspace":"/w","open":true,"#,
                r#""last_user_text":"fix the build","modified":"2026-12-01T10:00:00Z"},"#,
                r#"{"id":"s2","open":false}]}"#
            ),
        )
    });
    let rows = client.list_sessions("/w").await.unwrap();
    assert_eq!(request(&seen, 0).0, "GET /v1/sessions?workspace=%2Fw");
    let fields: Vec<_> = rows
        .iter()
        .map(|row| {
            (
                row.id.as_str(),
                row.name.as_str(),
                row.workspace.as_str(),
                row.last_user_text.as_str(),
                row.modified.as_str(),
            )
        })
        .collect();
    assert_eq!(
        fields,
        [
            ("s1", "dev", "/w", "fix the build", "2026-12-01T10:00:00Z"),
            ("s2", "", "", "", "")
        ]
    );
}

#[tokio::test]
async fn list_sessions_reports_the_server_error() {
    let (client, _seen, _dir) = stub(|_, _| {
        json_body(
            StatusCode::NOT_FOUND,
            r#"{"error":{"code":"not_found","message":"workspace not loaded"}}"#,
        )
    });
    let error = client.list_sessions("/other").await.unwrap_err();
    assert!(
        matches!(&error, Error::Http { status: 404, code, message }
            if code == "not_found" && message == "workspace not loaded"),
        "{error}"
    );
}

/// `POST /v1/sessions/{id}/local-commands` runs `/remember` without a model
/// turn; the call returns the `output` text of the reply.
#[tokio::test]
async fn memory_command_posts_the_invocation_and_returns_the_output() {
    let (client, seen, _dir) = stub(|_, target| {
        if target.starts_with("/v1/sessions/broken/") {
            json_body(
                StatusCode::INTERNAL_SERVER_ERROR,
                r#"{"error":{"code":"local_command_recording","message":"receipt not saved"}}"#,
            )
        } else {
            json_body(
                StatusCode::OK,
                r#"{"output":"Remembered.","error":false,"local_commands":[]}"#,
            )
        }
    });
    assert_eq!(
        client
            .memory_command("s1", "remember", "use tabs")
            .await
            .unwrap(),
        "Remembered."
    );
    assert_eq!(
        request(&seen, 0),
        (
            "POST /v1/sessions/s1/local-commands".into(),
            json!({ "name": "remember", "args": "use tabs" })
        )
    );
    let error = client
        .memory_command("broken", "remember", "x")
        .await
        .unwrap_err();
    assert!(
        matches!(&error, Error::Http { status: 500, code, .. } if code == "local_command_recording"),
        "{error}"
    );
}
