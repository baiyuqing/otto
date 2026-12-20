//! Goal child linkage through a built runner: the `goal_children` snapshot of
//! the session's task registry lets the agent loop record the sub-agent task
//! that an `agent` call starts on the open goal of the session.

use super::*;
use otto_core::goal::{Goal, OpenExecution, Phase};
use otto_core::model::Role;
use otto_core::provider::Request;
use otto_subagent::doubles::{FakeProvider, Hook, assistant_text, assistant_tool_call};
use otto_subagent::tasks::TaskStatus;

/// The user message of the parent turn. A request that carries it belongs to
/// the parent agent; every other request belongs to the sub-agent.
const PARENT_TEXT: &str = "Work on the open goal.";
const CHILD_PROMPT: &str = "Collect the fixture evidence.";
/// The note `otto_agent` records when a turn ends without a goal disposition
/// after its one correction request.
const NO_DISPOSITION_NOTE: &str =
    "The model ended without a goal disposition after a bounded correction.";

fn is_parent(request: &Request) -> bool {
    request
        .messages
        .iter()
        .any(|message| message.role == Role::User && message.text().contains(PARENT_TEXT))
}

/// A provider that answers the parent with one `agent` call and then text,
/// and blocks every sub-agent request until `release` is notified, so the
/// child task is not final during the parent turn.
fn goal_provider(release: &Arc<tokio::sync::Notify>) -> Arc<FakeProvider> {
    let provider = FakeProvider::new();
    let arguments = serde_json::json!({ "prompt": CHILD_PROMPT }).to_string();
    provider.add_route(
        is_parent,
        vec![
            assistant_tool_call("call_agent", "agent", &arguments, Usage::default()),
            assistant_text("parent done", Usage::default()),
        ],
    );
    provider.add_route(
        |request: &Request| !is_parent(request),
        vec![assistant_text("child done", Usage::default())],
    );
    let hook: Hook = {
        let release = Arc::clone(release);
        Arc::new(move |_cancel, request| {
            let child = !is_parent(request);
            let release = Arc::clone(&release);
            Box::pin(async move {
                if child {
                    release.notified().await;
                }
            })
        })
    };
    provider.set_hook(hook);
    provider
}

/// An `agent` call made while the session goal is open and ready links the
/// id of the task it started to the goal. The turn then ends without a
/// disposition, so the goal is interrupted and keeps the linked id.
#[tokio::test]
async fn an_agent_call_on_an_open_goal_links_the_started_child_task() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let release = Arc::new(tokio::sync::Notify::new());
    let home = builder.home.clone();
    let _provider_guard = crate::fixtures::register_provider(home.clone(), goal_provider(&release));
    crate::builder::TEST_SCRIPTED_SUBAGENT_HOMES
        .lock()
        .unwrap()
        .push(home);
    let session = session(&builder, "goal-session");
    let goal = Goal::new_draft(
        1,
        "Ship the fixture change.".into(),
        vec!["The fixture test passes.".into()],
        2,
    )
    .expect("valid draft")
    .activate(None)
    .expect("draft opens");
    assert!(goal.needs_disposition());
    assert!(
        otto_transcript::Session::compare_and_set_goal(&session, None, &goal)
            .await
            .expect("goal stored")
    );
    let runner = builder
        .build_runner(&session, &runtime(&builder))
        .await
        .expect("runner");
    let tasks = Arc::clone(runner.tasks().expect("task registry"));

    let error = run(&runner, PARENT_TEXT)
        .await
        .expect_err("a turn without a disposition fails");

    assert_eq!(
        error.to_string(),
        "Goal remains open: no verified disposition was submitted."
    );
    let started = tasks.list();
    assert_eq!(started.len(), 1, "tasks: {started:?}");
    let child = started[0].id.clone();
    assert!(!started[0].is_final(), "the blocked child is still open");
    let recorded = otto_transcript::Session::goal(&session).expect("goal kept");
    assert_eq!(recorded.child_ids(), std::slice::from_ref(&child));
    assert_eq!(
        recorded.phase(),
        &Phase::Open {
            execution: OpenExecution::Interrupted,
            note: NO_DISPOSITION_NOTE.into(),
        }
    );
    assert_eq!(recorded.objective(), "Ship the fixture change.");
    assert_eq!(recorded.criteria(), ["The fixture test passes."]);

    release.notify_one();
    let finished = tokio::time::timeout(
        Duration::from_secs(5),
        tasks.wait(&child, &CancellationToken::new()),
    )
    .await
    .expect("the child finishes once released")
    .expect("the child is listed");
    assert_eq!(finished.status, TaskStatus::Succeeded);
    runner.close();
}
