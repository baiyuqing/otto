//! Which provider clients `Builder::build_subagents` composes a runner for,
//! the session-backed pieces it wires (`parent_fork`, `child_mailbox`), and
//! the session sidecars of `Builder::session_journal` and
//! `Builder::sidecar_path`, plus the skill tool of `Builder::child_tools`.

use super::subagent_template_tests::{Harness, wait};
use super::*;
use otto_core::model::Usage;
use otto_subagent::TaskStatus;
use otto_subagent::doubles::{assistant_text, match_any};
use otto_subagent::runner::StartRequest;
use std::time::Duration;

/// Gives `harness.session` a session file holding one user message.
async fn save_session(harness: &Harness, prompt: &str) -> String {
    otto_transcript::Session::append(&harness.session, crate::fixtures::user(prompt))
        .await
        .expect("append");
    let path = harness.session.path();
    assert!(!path.is_empty(), "the session has a file");
    path
}

#[tokio::test]
async fn a_scripted_provider_gets_sub_agents_only_for_a_registered_home() {
    let registered = Harness::new(true);
    let (runner, tools, _resources) = registered.build(Vec::new());
    assert!(runner.is_some());
    let names: Vec<String> = tools.iter().map(|tool| tool.definition().name).collect();
    assert!(names.contains(&"agent".to_string()), "{names:?}");

    let unregistered = Harness::new(false);
    let (runner, tools, _resources) = unregistered.build(Vec::new());
    assert!(runner.is_none());
    assert!(tools.is_empty());
}

/// With a saved session the fork reads the session file: a prompt that the
/// file holds starts a child.
#[tokio::test]
async fn a_saved_session_can_fork_a_child_before_one_of_its_prompts() {
    let harness = Harness::new(true);
    save_session(&harness, "first prompt").await;
    harness
        .provider
        .add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let (runner, _tools, _resources) = harness.build(Vec::new());
    let runner = runner.expect("runner");
    let task = runner
        .start(StartRequest {
            prompt: "continue".into(),
            fork_before: "first prompt".into(),
            ..StartRequest::default()
        })
        .await
        .unwrap_or_else(|error| panic!("fork: {error}"));
    let finished = wait(&runner, &task, Duration::from_secs(10)).await;
    assert_eq!(finished.status, TaskStatus::Succeeded, "{}", finished.error);
    assert_eq!(finished.context, "inherit");
}

/// A message sent to a running child of a saved session is persisted in the
/// child's `<transcript>.inbox.json` sidecar.
#[tokio::test]
async fn a_message_to_a_running_child_is_persisted_beside_its_transcript() {
    let harness = Harness::new(true);
    save_session(&harness, "first prompt").await;
    harness
        .provider
        .add_route(match_any, vec![assistant_text("done", Usage::default())]);
    let (entered_sender, mut entered) = tokio::sync::mpsc::unbounded_channel();
    let release = CancellationToken::new();
    let hook: otto_subagent::doubles::Hook = {
        let release = release.clone();
        Arc::new(move |_cancel, _request| {
            let (entered_sender, release) = (entered_sender.clone(), release.clone());
            Box::pin(async move {
                let _ = entered_sender.send(());
                release.cancelled().await;
            })
        })
    };
    harness.provider.set_hook(hook);
    let (runner, tools, _resources) = harness.build(Vec::new());
    let runner = runner.expect("runner");
    let task = runner
        .start(StartRequest {
            prompt: "work".into(),
            ..StartRequest::default()
        })
        .await
        .expect("start");
    tokio::time::timeout(Duration::from_secs(10), entered.recv())
        .await
        .expect("the child reaches its provider call");

    let send = tools
        .iter()
        .find(|tool| tool.definition().name == "agent_send")
        .expect("agent_send");
    let arguments = serde_json::json!({"task_id": task.id, "message": "new fact"}).to_string();
    let arguments = serde_json::value::RawValue::from_string(arguments).expect("arguments");
    let result = send.execute(&arguments, &CancellationToken::new()).await;
    assert!(!result.is_error, "{result:?}");

    let child_path = runner.tasks().get(&task.id).expect("task").session_path;
    assert!(!child_path.is_empty(), "the child has a transcript file");
    let sidecar = otto_session::transcript_sidecar_path(Path::new(&child_path), "inbox.json");
    let persisted = std::fs::read_to_string(&sidecar)
        .unwrap_or_else(|error| panic!("{}: {error}", sidecar.display()));
    assert!(persisted.contains("new fact"), "{persisted}");

    release.cancel();
    wait(&runner, &task, Duration::from_secs(10)).await;
}

#[tokio::test]
async fn the_session_journal_is_written_beside_a_saved_session() {
    let harness = Harness::new(false);
    let path = save_session(&harness, "first prompt").await;
    let mut stderr = Vec::new();
    let journal = harness
        .builder
        .session_journal(&harness.session, "inputs.json", &mut stderr)
        .expect("a journal");
    journal.push(otto_core::inbox::Notification {
        text: "steer left".into(),
        ..Default::default()
    });
    let file = otto_session::transcript_sidecar_path(Path::new(&path), "inputs.json");
    let written = std::fs::read_to_string(&file)
        .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
    assert!(written.contains("steer left"), "{written}");
    assert!(stderr.is_empty());
}

#[tokio::test]
async fn a_session_sidecar_needs_a_saved_session_and_a_session_mode() {
    let mut harness = Harness::new(false);
    assert_eq!(
        harness.builder.sidecar_path(&harness.session, "inbox.json"),
        None
    );

    let path = save_session(&harness, "first prompt").await;
    assert_eq!(
        harness.builder.sidecar_path(&harness.session, "inbox.json"),
        Some(otto_session::transcript_sidecar_path(
            Path::new(&path),
            "inbox.json"
        ))
    );

    harness.builder.shared_mut().no_session = true;
    assert_eq!(
        harness.builder.sidecar_path(&harness.session, "inbox.json"),
        None
    );
    let mut stderr = Vec::new();
    assert!(
        harness
            .builder
            .session_journal(&harness.session, "inputs.json", &mut stderr)
            .is_none()
    );
}

#[test]
fn the_child_tools_include_the_skill_tool_only_with_skills() {
    let root = tempfile::tempdir().expect("root");
    let builder = crate::fixtures::builder(root.path(), &root.path().join("sessions"));
    let runtime = crate::fixtures::initial_runtime(&builder);
    let names = |skills: &otto_skill::Catalog| -> Vec<String> {
        builder
            .child_tools(&runtime, false, 4096, &[], skills, "session-1")
            .expect("child tools")
            .iter()
            .map(|tool| tool.definition().name)
            .collect()
    };
    assert!(!names(&otto_skill::Catalog::default()).contains(&"skill".to_string()));

    crate::fixtures::write_skill(root.path(), "review", "Review changes", "Review carefully.");
    let (skills, warnings) = otto_skill::Catalog::discover(&[root.path().join(".otto/skills")]);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(skills.len(), 1);
    assert!(names(&skills).contains(&"skill".to_string()));
}
