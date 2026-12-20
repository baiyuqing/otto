//! Attached session, approval, permission, sandbox, input and skill commands
//! against an in-process serve stand-in. Each test checks the request serve
//! received and the reply the TUI gets, so a command that falls through to
//! the `not available with --attach` arm fails.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::http::{Method, StatusCode, Uri};
use axum::response::Response;
use serde_json::{Value, json};

use super::*;
use otto_controller::management::{Reply as Managed, Request as Asked};
use otto_http_client::Client;

/// `METHOD path[?query]` and the parsed JSON body of every request.
type RequestLog = Arc<Mutex<Vec<(String, Value)>>>;

fn skill() -> Value {
    json!({
        "name": "lint", "description": "Run the linter", "contract": null,
        "directory": "/skills/lint", "path": "/skills/lint/SKILL.md",
    })
}

/// The reply of the stand-in serve for one request.
fn route(method: &str, path: &str, body: &Value) -> (StatusCode, Value) {
    let ok = StatusCode::OK;
    match (method, path) {
        ("POST", "/v1/sessions") => {
            let id = body["resume"].as_str().unwrap_or("s2");
            (ok, json!({ "id": id }))
        }
        ("GET", p) if p.ends_with("/history") => (ok, json!([])),
        ("GET", "/v1/sessions/s1/approval-policy") => (
            ok,
            json!({ "policy": "never", "reviewer": "user", "revision": 3 }),
        ),
        ("GET", "/v1/approvals") => (ok, json!({ "requests": [], "cursor": 0 })),
        ("GET", "/v1/approvals/ap2") => (ok, json!({ "id": "ap2", "revision": 4 })),
        ("POST", "/v1/approvals/ap2/decision") => (ok, json!({})),
        ("POST", "/v1/sessions/s1/approvals/ap1") => (ok, json!({})),
        ("POST", "/v1/sessions/s1/local-commands") => (ok, json!({ "output": "saved" })),
        ("POST", "/v1/sessions/s1/fork") => (ok, json!({ "id": "f1", "prompt": "draft text" })),
        ("PATCH", "/v1/sessions/s1") => (ok, json!({})),
        ("POST", "/v1/sandbox/reload") => {
            (ok, json!({ "summary": "Seatbelt sandbox, network off" }))
        }
        ("POST", "/v1/sessions/s1/inputs") => {
            let admission = match body["text"].as_str() {
                Some("start now") => "idle",
                Some("wait") => "approval_pending",
                _ => "steered",
            };
            (ok, json!(admission))
        }
        ("GET", "/v1/sessions/s1/skill-manager") => (
            ok,
            json!({ "global_enabled": true, "skills": [{ "skill": skill(), "enabled": true, "loaded": false }] }),
        ),
        ("GET", "/v1/sessions/s1/skill-manager/lint") => {
            (ok, json!({ "skill": skill(), "body": "Run cargo clippy." }))
        }
        ("POST", "/v1/sessions/s1/skills/lint/disable") => (ok, json!({})),
        ("GET", p) if p.starts_with("/v1/sessions/") => {
            let id = p.trim_start_matches("/v1/sessions/");
            (ok, json!({ "id": id, "thinking": "" }))
        }
        _ => (
            StatusCode::NOT_FOUND,
            json!({ "error": { "code": "not_found", "message": "no route" } }),
        ),
    }
}

fn serve_stand_in() -> (Arc<Remote>, RequestLog) {
    let log = RequestLog::default();
    let seen = log.clone();
    let app = Router::new().fallback(move |method: Method, uri: Uri, body: Bytes| {
        let seen = seen.clone();
        async move {
            let sent: Value = serde_json::from_slice(&body).unwrap_or_default();
            let target = uri
                .path_and_query()
                .map_or_else(String::new, |p| p.to_string());
            seen.lock()
                .unwrap()
                .push((format!("{method} {target}"), sent.clone()));
            let (status, reply) = route(method.as_str(), uri.path(), &sent);
            Response::builder()
                .status(status)
                .header("content-type", "application/json")
                .body(Body::from(reply.to_string()))
                .unwrap()
        }
    });
    let remote = Remote::for_client(Client::in_process(app), "s1");
    (Arc::new(remote), log)
}

fn ticket() -> Ticket {
    Ticket {
        workspace: "/work".into(),
        session: "s1".into(),
        surface: 0,
        generation: 1,
    }
}

async fn command(remote: &Arc<Remote>, command: Command) -> Result<Reply, String> {
    remote_request(remote.clone(), &ticket(), Request::Command(command)).await
}

/// The message, whether history was replaced, and the follow-up prompt.
fn operation(
    reply: Reply,
) -> (
    String,
    Option<Vec<otto_core::model::Message>>,
    Option<String>,
) {
    match reply {
        Reply::Operation {
            message,
            history,
            prompt,
            ..
        } => (message, history, prompt),
        other => panic!("operation reply expected, got {other:?}"),
    }
}

fn requests(log: &RequestLog) -> Vec<(String, Value)> {
    log.lock().unwrap().clone()
}

#[tokio::test]
async fn attached_memory_command_posts_the_name_and_args_and_replaces_the_history() {
    let (remote, log) = serve_stand_in();
    let (message, history, prompt) = operation(
        command(
            &remote,
            Command::MemoryInvocation {
                name: "remember".into(),
                args: "--kind note keep it short".into(),
            },
        )
        .await
        .unwrap(),
    );
    assert_eq!(message, "");
    assert_eq!(history, Some(Vec::new()));
    assert_eq!(prompt, None);
    assert_eq!(
        requests(&log)[0],
        (
            "POST /v1/sessions/s1/local-commands".to_string(),
            json!({ "name": "remember", "args": "--kind note keep it short" })
        )
    );
}

#[tokio::test]
async fn attached_new_session_opens_one_in_the_workspace_and_switches_to_it() {
    let (remote, log) = serve_stand_in();
    let (message, history, _) = operation(command(&remote, Command::NewSession).await.unwrap());
    assert_eq!(message, "Session: s2");
    assert_eq!(history, Some(Vec::new()));
    assert_eq!(remote.session(), "s2");
    assert_eq!(
        requests(&log)[0],
        (
            "POST /v1/sessions".to_string(),
            json!({ "workspace": "/work" })
        )
    );
}

#[tokio::test]
async fn attached_resume_opens_the_stored_session_by_id() {
    let (remote, log) = serve_stand_in();
    let (message, history, _) = operation(
        command(&remote, Command::Resume("s3".into()))
            .await
            .unwrap(),
    );
    assert_eq!(message, "Session: s3");
    assert_eq!(history, Some(Vec::new()));
    assert_eq!(remote.session(), "s3");
    assert_eq!(
        requests(&log)[0],
        ("POST /v1/sessions".to_string(), json!({ "resume": "s3" }))
    );
}

#[tokio::test]
async fn attached_fork_switches_to_the_fork_and_returns_its_draft() {
    let (remote, log) = serve_stand_in();
    let reply = command(&remote, Command::Fork("entry-7".into()))
        .await
        .unwrap();
    let Reply::Forked {
        message,
        info,
        history,
        draft,
    } = reply
    else {
        panic!("forked reply expected, got {reply:?}")
    };
    assert_eq!(
        message,
        "Forked: f1\nThe prompt is in the editor; edit it or send it as is."
    );
    assert_eq!(info.session_id, "f1");
    assert!(history.is_empty());
    assert_eq!(draft.as_deref(), Some("draft text"));
    let log = requests(&log);
    assert_eq!(
        log[0],
        (
            "POST /v1/sessions/s1/fork".to_string(),
            json!({ "before": "entry-7" })
        )
    );
    assert_eq!(
        log[1],
        ("POST /v1/sessions".to_string(), json!({ "resume": "f1" }))
    );
}

#[tokio::test]
async fn attached_rename_patches_the_session_name() {
    let (remote, log) = serve_stand_in();
    let (message, history, _) = operation(
        command(&remote, Command::Rename("release notes".into()))
            .await
            .unwrap(),
    );
    assert_eq!(message, "Session name: release notes");
    assert_eq!(history, None);
    assert_eq!(
        requests(&log)[0],
        (
            "PATCH /v1/sessions/s1".to_string(),
            json!({ "name": "release notes" })
        )
    );
}

#[tokio::test]
async fn attached_permissions_reports_the_session_policy_and_approval_counts() {
    let (remote, log) = serve_stand_in();
    let (message, _, _) = operation(
        command(&remote, Command::Permissions(String::new()))
            .await
            .unwrap(),
    );
    assert_eq!(
        message,
        "Approval mode: NEVER (reviewer disabled)\nApproval policy: never\nReviewer: user (disabled)\n\
         Revision: 3\n0 human pending · 0 reviewing · 0 application failed"
    );
    let targets: Vec<String> = requests(&log)
        .into_iter()
        .map(|(target, _)| target)
        .collect();
    assert_eq!(
        targets[..2],
        [
            "GET /v1/sessions/s1/approval-policy",
            "GET /v1/approvals?session_id=s1"
        ]
    );
}

#[tokio::test]
async fn attached_sandbox_reload_reports_the_server_summary() {
    let (remote, log) = serve_stand_in();
    let (message, history, _) = operation(command(&remote, Command::SandboxReload).await.unwrap());
    assert_eq!(message, "Sandbox: Seatbelt sandbox, network off");
    assert_eq!(history, None);
    assert_eq!(requests(&log)[0].0, "POST /v1/sandbox/reload");
}

#[tokio::test]
async fn attached_decision_reads_the_revision_unless_one_is_given() {
    let (remote, log) = serve_stand_in();
    let (message, _, _) = operation(
        command(
            &remote,
            Command::DecideApproval {
                id: "ap2".into(),
                allow: true,
                feedback: "looks fine".into(),
                revision: None,
            },
        )
        .await
        .unwrap(),
    );
    assert_eq!(message, "Decision recorded for ap2.");
    let decision = |revision: u64, option: &str, feedback: &str| json!({ "session_id": "s1", "revision": revision, "option_id": option, "feedback": feedback });
    let sent = requests(&log);
    assert_eq!(sent[0].0, "GET /v1/approvals/ap2?session_id=s1");
    assert_eq!(
        sent[1],
        (
            "POST /v1/approvals/ap2/decision".to_string(),
            decision(4, "approve", "looks fine")
        )
    );

    let (remote, log) = serve_stand_in();
    let (message, _, _) = operation(
        command(
            &remote,
            Command::DecideApproval {
                id: "ap2".into(),
                allow: false,
                feedback: String::new(),
                revision: Some(9),
            },
        )
        .await
        .unwrap(),
    );
    assert_eq!(message, "Decision recorded for ap2.");
    assert_eq!(
        requests(&log)[0],
        (
            "POST /v1/approvals/ap2/decision".to_string(),
            decision(9, "reject", "")
        )
    );
}

#[tokio::test]
async fn attached_approve_and_deny_post_the_decision() {
    for (command_value, decision, expected) in [
        (Command::Approve("ap1".into()), "allow", "Approved ap1."),
        (Command::Deny("ap1".into()), "deny", "Denied ap1."),
    ] {
        let (remote, log) = serve_stand_in();
        let (message, history, prompt) = operation(command(&remote, command_value).await.unwrap());
        assert_eq!(message, expected);
        assert_eq!(history, None);
        assert_eq!(prompt, None);
        assert_eq!(
            requests(&log)[0],
            (
                "POST /v1/sessions/s1/approvals/ap1".to_string(),
                json!({ "decision": decision })
            )
        );
    }
}

#[tokio::test]
async fn attached_input_admission_reports_steering_idle_and_pending_approval() {
    let (remote, log) = serve_stand_in();
    let (message, _, prompt) = operation(
        command(&remote, Command::AdmitInput("look here".into()))
            .await
            .unwrap(),
    );
    assert_eq!(
        message,
        "Guidance queued for the active task: look here\nIt will be delivered at the next safe boundary."
    );
    assert_eq!(prompt, None);
    assert_eq!(
        requests(&log)[0],
        (
            "POST /v1/sessions/s1/inputs".to_string(),
            json!({ "text": "look here", "client_source": "tui" })
        )
    );

    let (remote, _log) = serve_stand_in();
    let (message, _, prompt) = operation(
        command(&remote, Command::AdmitInput("start now".into()))
            .await
            .unwrap(),
    );
    assert_eq!(message, "");
    assert_eq!(prompt.as_deref(), Some("start now"));

    let (remote, _log) = serve_stand_in();
    let (message, _, prompt) = operation(
        command(&remote, Command::AdmitInput("wait".into()))
            .await
            .unwrap(),
    );
    assert_eq!(
        message,
        "The task is waiting for approval; respond to that approval before steering it."
    );
    assert_eq!(prompt, None);
}

#[tokio::test]
async fn attached_thinking_without_a_saved_level_adds_no_save_notice() {
    let (remote, log) = serve_stand_in();
    let (message, _, _) = operation(
        command(
            &remote,
            Command::SetThinking {
                thinking: String::new(),
                save: true,
            },
        )
        .await
        .unwrap(),
    );
    assert_eq!(message, "Thinking: default");
    assert_eq!(requests(&log)[0].0, "GET /v1/sessions/s1");
}

#[tokio::test]
async fn attached_skill_manager_info_and_detail_read_the_skill_routes() {
    let (remote, log) = serve_stand_in();
    let expected: otto_skill::Skill = serde_json::from_value(skill()).unwrap();
    let reply = remote_request(
        remote.clone(),
        &ticket(),
        Request::Management(Asked::SkillManager),
    )
    .await
    .unwrap();
    let Reply::Management(Managed::SkillManager(manager)) = reply else {
        panic!("skill manager reply expected, got {reply:?}")
    };
    assert!(manager.global_enabled);
    assert_eq!(manager.skills.len(), 1);
    assert_eq!(manager.skills[0].skill, expected);
    assert!(manager.skills[0].enabled);
    assert!(!manager.skills[0].loaded);

    let reply = remote_request(
        remote.clone(),
        &ticket(),
        Request::Management(Asked::SkillInfo("lint".into())),
    )
    .await
    .unwrap();
    let Reply::Management(Managed::SkillInfo(info)) = reply else {
        panic!("skill info reply expected, got {reply:?}")
    };
    assert_eq!(info.skill, expected);
    assert_eq!(info.body, "Run cargo clippy.");

    let reply = remote_request(
        remote.clone(),
        &ticket(),
        Request::Management(Asked::SkillDetail("lint".into())),
    )
    .await
    .unwrap();
    let Reply::Management(Managed::SkillDetail { skill, body }) = reply else {
        panic!("skill detail reply expected, got {reply:?}")
    };
    assert_eq!(skill, expected);
    assert_eq!(body, "Run cargo clippy.");
    let targets: Vec<String> = requests(&log)
        .into_iter()
        .map(|(target, _)| target)
        .collect();
    assert_eq!(
        targets,
        [
            "GET /v1/sessions/s1/skill-manager",
            "GET /v1/sessions/s1/skill-manager/lint",
            "GET /v1/sessions/s1/skill-manager/lint"
        ]
    );
}

#[tokio::test]
async fn attached_skill_set_as_a_command_posts_the_preference() {
    let (remote, log) = serve_stand_in();
    let reply = command(
        &remote,
        Command::Management(Asked::SkillSet {
            name: "lint".into(),
            enabled: false,
        }),
    )
    .await
    .unwrap();
    let Reply::Management(Managed::SkillSet(message)) = reply else {
        panic!("skill set reply expected, got {reply:?}")
    };
    assert_eq!(
        message,
        "skill lint preference is disabled; restart Otto to apply the active catalog \
         (activation also requires [skills].enabled = true)"
    );
    assert_eq!(
        requests(&log),
        [(
            "POST /v1/sessions/s1/skills/lint/disable".to_string(),
            json!({})
        )]
    );
}
