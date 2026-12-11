//! Attached `/task`, `/timers`, `/mcp`, `/archive` and `/delete` dispatch
//! against a stand-in serve.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{Method, StatusCode, Uri};
use axum::response::Response;
use serde_json::json;

use super::*;
use otto_http_client::Client;

type RequestLog = Arc<Mutex<Vec<(String, serde_json::Value)>>>;

fn reply(status: StatusCode, body: serde_json::Value) -> Response {
    let body = if status == StatusCode::NO_CONTENT {
        String::new()
    } else {
        body.to_string()
    };
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap()
}

fn task_record() -> serde_json::Value {
    json!({
        "id": "a1", "agent": "explorer", "description": "look around", "status": "running",
        "created_at": "2023-11-14T22:13:20Z", "steps": 1, "tool_calls": 0,
        "usage": serde_json::to_value(otto_core::model::Usage::default()).unwrap(),
        "usage_present": false,
    })
}

fn route(method: &str, path: &str) -> (StatusCode, serde_json::Value) {
    let ok = StatusCode::OK;
    match (method, path) {
        ("GET", "/v1/observer/workflows") => (
            ok,
            json!({
                "runs": [{
                    "id": "run", "workflow": "review", "status": "canceling",
                    "created_at": "2026-11-30T00:00:00Z", "elapsed_secs": 7
                }],
                "running": 2, "waiting": 1, "truncated": false
            }),
        ),
        ("GET", "/v1/observer/workflows/gone") => (
            StatusCode::NOT_FOUND,
            json!({ "error": { "code": "workflow_run_not_found", "message": "no such run" } }),
        ),
        ("GET", "/v1/observer/workflows/r%201/steps/s%2F1") => (
            ok,
            json!({
                "run": "r 1", "step": "s/1", "kind": "agent", "status": "running", "attempt": 2,
                "prompt": "p", "prompt_truncated": false, "result": "", "result_truncated": false,
                "source": null,
                "attempts": [{
                    "attempt": 2, "status": "running", "started_at": "2026-11-30T00:00:00Z",
                    "finished_at": null, "elapsed_secs": null, "error": ""
                }],
                "attempts_truncated": false, "approval": null,
                "events": [], "events_truncated": false
            }),
        ),
        ("GET", "/v1/observer/workflows/r%201/steps/nope") => (
            StatusCode::NOT_FOUND,
            json!({ "error": { "code": "workflow_step_not_found", "message": "no such step" } }),
        ),
        ("GET", "/v1/observer/workflows/r%201/steps/s%2F1/transcript") => (
            ok,
            json!({
                "run": "r 1", "step": "s/1", "attempt": 2, "state": "available", "truncated": true,
                "entries": [{
                    "kind": "tool", "text": "", "tool_name": "bash", "tool_args": "ls",
                    "tool_output": "a", "tool_done": true, "tool_error": false
                }]
            }),
        ),
        ("GET", "/v1/observer/workflows/r%201/steps/nope/transcript") => (
            StatusCode::NOT_FOUND,
            json!({ "error": { "code": "workflow_attempt_not_found", "message": "no attempt" } }),
        ),
        ("GET", "/v1/observer/workflows/r%201/events") => (
            ok,
            json!({
                "events": [{
                    "seq": 7, "occurred_at": "2026-11-30T00:00:00Z", "kind": "step_started",
                    "step_id": "s/1", "status": "running"
                }],
                "next_after": 7, "more": true
            }),
        ),
        ("GET", "/v1/observer/workflows/gone/events") => (
            StatusCode::NOT_FOUND,
            json!({ "error": { "code": "workflow_run_not_found", "message": "no such run" } }),
        ),
        ("GET", "/v1/sessions/s1/tasks") => (ok, json!({ "tasks": [task_record()] })),
        ("GET", "/v1/sessions/s1/tasks/a1") => {
            let mut detail = task_record();
            detail["history"] = json!([]);
            (ok, detail)
        }
        ("POST", "/v1/sessions/s1/tasks/a1/cancel") => (ok, task_record()),
        ("POST", "/v1/sessions/s1/tasks/done/cancel") => (
            StatusCode::CONFLICT,
            json!({ "error": { "code": "task_done", "message": "task already finished" } }),
        ),
        ("GET", "/v1/sessions/s1/timers") => (ok, json!({ "timers": [timer_record()] })),
        ("POST", "/v1/sessions/s1/timers/t1/cancel") => (ok, timer_record()),
        ("GET", "/v1/sessions/s1/mcp") => (
            ok,
            json!({ "servers": [
                { "name": "docs", "transport": "http", "protocol_version": "2026-07-28",
                  "state": "connected", "tools": 3, "error": null },
                { "name": "broken", "transport": "stdio", "protocol_version": null,
                  "state": "failed", "tools": 0, "error": "spawn failed" },
            ] }),
        ),
        ("POST", "/v1/sessions/s1/sandbox/changes") => (
            ok,
            json!({
                "summary": "Seatbelt sandbox, network allowed",
                "change_summary": "network allow",
                "config_path": "/c/config.toml",
                "followup": "retry the command",
            }),
        ),
        ("POST", "/v1/sessions/s1/approvals/ap1") => (
            ok,
            json!({ "decision": "allow", "always": true, "followup": "retry echo hi" }),
        ),
        ("POST", "/v1/sessions") => (ok, json!({ "id": "s2" })),
        ("GET", "/v1/sessions/s2/history") => (ok, json!([])),
        ("GET", "/v1/sessions/s1") => (ok, json!({ "id": "s1" })),
        ("GET", "/v1/sessions/s2") => (ok, json!({ "id": "s2" })),
        ("POST", p) if p.ends_with("/archive") => {
            (ok, json!({ "archived_path": "/w/archive/x.jsonl" }))
        }
        ("DELETE", p) if p.ends_with("/permanent") => (StatusCode::NO_CONTENT, json!(null)),
        _ => (
            StatusCode::NOT_FOUND,
            json!({ "error": { "code": "not_found", "message": "no route" } }),
        ),
    }
}

fn timer_record() -> serde_json::Value {
    json!({ "id": "t1", "fire_at": "2026-11-08T10:00:00Z", "message": "stretch" })
}

fn serve_stand_in() -> (Arc<Remote>, RequestLog, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("serve.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let log = RequestLog::default();
    let seen = log.clone();
    let app = Router::new().fallback(move |method: Method, uri: Uri, body: Bytes| {
        let seen = seen.clone();
        async move {
            let sent = serde_json::from_slice(&body).unwrap_or_default();
            // Observer routes are workspace-scoped by query, so record it.
            let target = if uri.path().starts_with("/v1/observer") {
                uri.path_and_query()
                    .map_or_else(String::new, |p| p.to_string())
            } else {
                uri.path().to_string()
            };
            seen.lock()
                .unwrap()
                .push((format!("{method} {target}"), sent));
            let (status, body) = route(method.as_str(), uri.path());
            reply(status, body)
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let remote = Remote::for_client(Client::new(&socket).unwrap(), "s1");
    (Arc::new(remote), log, dir)
}

fn ticket() -> Ticket {
    Ticket {
        workspace: "/work".into(),
        session: "s1".into(),
        surface: 0,
        generation: 1,
    }
}

async fn run(remote: &Arc<Remote>, request: Request) -> Result<Reply, String> {
    remote_request(remote.clone(), &ticket(), request).await
}

fn management(request: otto_runtime::app::management::Request) -> Request {
    Request::Management(request)
}

#[tokio::test]
async fn workspace_memory_attach_declines_before_any_http_request() {
    let (remote, log, _dir) = serve_stand_in();
    for request in [
        Request::WorkspaceMemoryPage(None),
        Request::WorkspaceMemoryQuery { sent_at: 1 },
        Request::WorkspaceMemoryDetail {
            id: "record".into(),
            revision: "1".into(),
        },
    ] {
        assert_eq!(
            run(&remote, request).await.unwrap_err(),
            WORKSPACE_MEMORY_LOCAL_ONLY
        );
    }
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn attached_workflow_reads_send_the_session_workspace_and_preserve_wire_values() {
    let (remote, log, _dir) = serve_stand_in();
    let Reply::WorkflowRuns(list) = run(&remote, Request::WorkflowRuns { limit: 100 })
        .await
        .unwrap()
    else {
        panic!("runs reply")
    };
    assert_eq!(list.runs[0].status, "canceling");
    assert_eq!(
        (list.runs[0].created_at.as_str(), list.runs[0].elapsed_secs),
        ("2026-11-30T00:00:00Z", 7)
    );
    assert_eq!((list.running, list.waiting, list.truncated), (2, 1, false));
    let missing = run(&remote, Request::WorkflowRun("gone".into()))
        .await
        .unwrap();
    assert!(matches!(missing, Reply::WorkflowRun { run, detail: None } if run == "gone"));
    let seen = log.lock().unwrap();
    // The ticket's workspace is the server session's workspace ("/work").
    assert_eq!(
        seen[0].0,
        "GET /v1/observer/workflows?workspace=%2Fwork&limit=100"
    );
    assert_eq!(
        seen[1].0,
        "GET /v1/observer/workflows/gone?workspace=%2Fwork"
    );
}

#[tokio::test]
async fn attached_workflow_step_and_events_send_encoded_paths_and_the_session_workspace() {
    let (remote, log, _dir) = serve_stand_in();
    let step = Request::WorkflowStep {
        run: "r 1".into(),
        step: "s/1".into(),
    };
    let Reply::WorkflowStep {
        run: r,
        step: s,
        detail,
    } = run(&remote, step).await.unwrap()
    else {
        panic!("step reply")
    };
    let detail = detail.unwrap();
    assert_eq!((r.as_str(), s.as_str()), ("r 1", "s/1"));
    assert_eq!((detail.status.as_str(), detail.attempt), ("running", 2));
    let missing = Request::WorkflowStep {
        run: "r 1".into(),
        step: "nope".into(),
    };
    assert!(matches!(
        run(&remote, missing).await.unwrap(),
        Reply::WorkflowStep { step, detail: None, .. } if step == "nope"
    ));
    let events = Request::WorkflowEvents {
        run: "r 1".into(),
        after: 3,
    };
    let Reply::WorkflowEvents { run: r, page } = run(&remote, events).await.unwrap() else {
        panic!("events reply")
    };
    let page = page.unwrap();
    assert_eq!(r, "r 1");
    assert_eq!(
        (page.events[0].seq, page.next_after, page.more),
        (7, 7, true)
    );
    let gone = Request::WorkflowEvents {
        run: "gone".into(),
        after: 0,
    };
    assert!(matches!(
        run(&remote, gone).await.unwrap(),
        Reply::WorkflowEvents { page: None, .. }
    ));
    let seen = log.lock().unwrap();
    assert_eq!(
        seen[0].0,
        "GET /v1/observer/workflows/r%201/steps/s%2F1?workspace=%2Fwork"
    );
    assert_eq!(
        seen[1].0,
        "GET /v1/observer/workflows/r%201/steps/nope?workspace=%2Fwork"
    );
    let events_target = &seen[2].0;
    assert!(events_target.starts_with("GET /v1/observer/workflows/r%201/events?"));
    for part in ["workspace=%2Fwork", "after=3", "limit=200"] {
        assert!(events_target.contains(part), "{events_target}");
    }
    assert!(
        seen[3]
            .0
            .starts_with("GET /v1/observer/workflows/gone/events?")
    );
}

#[tokio::test]
async fn attached_workflow_transcript_sends_encoded_paths_and_maps_missing_attempts_to_none() {
    let (remote, log, _dir) = serve_stand_in();
    let request = Request::WorkflowTranscript {
        run: "r 1".into(),
        step: "s/1".into(),
    };
    let Reply::WorkflowTranscript {
        run: r,
        step: s,
        transcript,
    } = run(&remote, request).await.unwrap()
    else {
        panic!("transcript reply")
    };
    let transcript = transcript.unwrap();
    assert_eq!((r.as_str(), s.as_str()), ("r 1", "s/1"));
    assert_eq!((transcript.attempt, transcript.truncated), (2, true));
    assert_eq!(transcript.entries[0].tool_name, "bash");
    let missing = Request::WorkflowTranscript {
        run: "r 1".into(),
        step: "nope".into(),
    };
    assert!(matches!(
        run(&remote, missing).await.unwrap(),
        Reply::WorkflowTranscript { step, transcript: None, .. } if step == "nope"
    ));
    let seen = log.lock().unwrap();
    assert_eq!(
        seen[0].0,
        "GET /v1/observer/workflows/r%201/steps/s%2F1/transcript?workspace=%2Fwork"
    );
    assert_eq!(
        seen[1].0,
        "GET /v1/observer/workflows/r%201/steps/nope/transcript?workspace=%2Fwork"
    );
}

#[tokio::test]
async fn attached_tasks_list_and_detail_return_wire_records() {
    use otto_runtime::app::management::{Reply as Managed, Request as Asked};
    let (remote, _log, _dir) = serve_stand_in();
    let Reply::Management(Managed::Tasks(tasks)) =
        run(&remote, management(Asked::Tasks)).await.unwrap()
    else {
        panic!("tasks reply")
    };
    assert_eq!(tasks[0].id, "a1");
    let Reply::Management(Managed::Task(task)) = run(&remote, management(Asked::Task("a1".into())))
        .await
        .unwrap()
    else {
        panic!("task reply")
    };
    assert_eq!(task.description, "look around");
    let missing = run(&remote, management(Asked::Task("zzz".into())))
        .await
        .unwrap_err();
    assert_eq!(missing, "task not found");
}

#[tokio::test]
async fn attached_task_cancel_reports_the_id_and_the_server_conflict_text() {
    use otto_runtime::app::management::{Reply as Managed, Request as Asked};
    let (remote, log, _dir) = serve_stand_in();
    let reply = run(&remote, management(Asked::TaskCancel("a1".into())))
        .await
        .unwrap();
    assert!(matches!(reply, Reply::Management(Managed::TaskCancelled(id)) if id == "a1"));
    assert_eq!(
        log.lock().unwrap()[0].0,
        "POST /v1/sessions/s1/tasks/a1/cancel"
    );
    let error = run(&remote, management(Asked::TaskCancel("done".into())))
        .await
        .unwrap_err();
    assert!(error.contains("task_done"), "{error}");
}

#[tokio::test]
async fn attached_timers_list_and_cancel() {
    use otto_runtime::app::management::{Reply as Managed, Request as Asked};
    let (remote, _log, _dir) = serve_stand_in();
    let Reply::Management(Managed::Timers(timers)) =
        run(&remote, management(Asked::Timers)).await.unwrap()
    else {
        panic!("timers reply")
    };
    assert_eq!(timers[0].message, "stretch");
    let Reply::Management(Managed::TimerCancelled(timer)) =
        run(&remote, management(Asked::TimerCancel("t1".into())))
            .await
            .unwrap()
    else {
        panic!("timer cancel reply")
    };
    assert_eq!(timer.id, "t1");
}

#[tokio::test]
async fn attached_mcp_status_converts_wire_rows_to_server_status() {
    use otto_runtime::app::management::{Reply as Managed, Request as Asked};
    use otto_runtime::mcp::{Era, ServerState};
    let (remote, _log, _dir) = serve_stand_in();
    let Reply::Management(Managed::McpStatus(rows)) =
        run(&remote, management(Asked::McpStatus)).await.unwrap()
    else {
        panic!("mcp reply")
    };
    assert_eq!(rows[0].era, Some(Era::Modern));
    assert_eq!(rows[0].state, ServerState::Connected { tools: 3 });
    assert_eq!(rows[1].state, ServerState::Failed("spawn failed".into()));
    assert_eq!(rows[1].transport, "stdio");
}

#[tokio::test]
async fn archiving_the_current_session_opens_a_new_one_in_the_workspace() {
    let (remote, log, _dir) = serve_stand_in();
    let reply = run(&remote, Request::Command(Command::Archive("s1".into())))
        .await
        .unwrap();
    let Reply::Operation {
        message, history, ..
    } = reply
    else {
        panic!("operation reply")
    };
    assert_eq!(message, "Archived: /w/archive/x.jsonl\nSession: s2");
    assert!(history.is_some());
    assert_eq!(remote.session(), "s2");
    let log = log.lock().unwrap();
    assert_eq!(log[0].0, "POST /v1/sessions/s1/archive");
    assert_eq!(
        log[1],
        (
            "POST /v1/sessions".to_string(),
            json!({ "workspace": "/work" })
        )
    );
}

#[tokio::test]
async fn deleting_another_session_keeps_the_current_session() {
    let (remote, log, _dir) = serve_stand_in();
    let reply = run(&remote, Request::Command(Command::Delete("old".into())))
        .await
        .unwrap();
    let Reply::Operation {
        message, history, ..
    } = reply
    else {
        panic!("operation reply")
    };
    assert_eq!(message, "Session permanently deleted.");
    assert!(history.is_none());
    assert_eq!(remote.session(), "s1");
    assert_eq!(
        log.lock().unwrap()[0],
        (
            "DELETE /v1/sessions/old/permanent".to_string(),
            json!({ "confirm": "old" })
        )
    );
}

#[tokio::test]
async fn deleting_the_current_session_opens_a_new_one() {
    let (remote, _log, _dir) = serve_stand_in();
    let reply = run(&remote, Request::Command(Command::Delete("s1".into())))
        .await
        .unwrap();
    let Reply::Operation {
        message, history, ..
    } = reply
    else {
        panic!("operation reply")
    };
    assert_eq!(message, "Session permanently deleted.\nSession: s2");
    assert!(history.is_some());
}

#[tokio::test]
async fn attached_sandbox_changes_post_the_change_and_submit_the_followup() {
    let cases = [
        (
            Command::SandboxAllow("/data".into()),
            "allow_read_path",
            "/data",
        ),
        (Command::SandboxNetwork("allow".into()), "network", "allow"),
        (
            Command::SandboxExclude("git status".into()),
            "exclude_command",
            "git status",
        ),
    ];
    for (command, change, value) in cases {
        // One stand-in per command: each command refreshes the session info.
        let (remote, log, _dir) = serve_stand_in();
        let Reply::Operation {
            message, prompt, ..
        } = run(&remote, Request::Command(command)).await.unwrap()
        else {
            panic!("operation reply")
        };
        assert!(
            message.starts_with("Sandbox: Seatbelt sandbox, network allowed (network allow)"),
            "{message}"
        );
        assert_eq!(prompt.as_deref(), Some("retry the command"));
        let log = log.lock().unwrap();
        let (path, sent) = log
            .iter()
            .rev()
            .find(|(path, _)| path.ends_with("/sandbox/changes"))
            .unwrap();
        assert_eq!(path, "POST /v1/sessions/s1/sandbox/changes");
        assert_eq!(sent, &json!({ "change": change, "value": value }));
        if change == "exclude_command" {
            assert!(
                message.contains("in /c/config.toml and reloaded"),
                "{message}"
            );
        }
    }
}

#[tokio::test]
async fn attached_approve_always_submits_the_server_followup() {
    let (remote, log, _dir) = serve_stand_in();
    let Reply::Operation {
        message, prompt, ..
    } = run(
        &remote,
        Request::Command(Command::ApproveAlways("ap1".into())),
    )
    .await
    .unwrap()
    else {
        panic!("operation reply")
    };
    assert_eq!(message, "Approved ap1.");
    assert_eq!(prompt.as_deref(), Some("retry echo hi"));
    assert_eq!(
        log.lock().unwrap()[0],
        (
            "POST /v1/sessions/s1/approvals/ap1".to_string(),
            json!({ "decision": "allow", "always": true })
        )
    );
}

#[tokio::test]
async fn attached_sandbox_path_preview_resolves_on_the_client() {
    let (remote, log, _dir) = serve_stand_in();
    let target = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(target.path()).unwrap();
    let reply = run(
        &remote,
        Request::SandboxPath(target.path().to_string_lossy().into_owned()),
    )
    .await
    .unwrap();
    assert!(matches!(reply, Reply::SandboxPath(path) if path == canonical.to_string_lossy()));
    let missing = run(
        &remote,
        Request::SandboxPath("/nonexistent/otto-preview".into()),
    )
    .await;
    assert!(missing.is_err());
    assert!(
        log.lock().unwrap().is_empty(),
        "the preview must not call serve"
    );
}
