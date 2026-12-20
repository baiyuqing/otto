//! Scheduled prompt runs: the reply collector, a run in a new session and
//! the notice sink.

use super::*;
use crate::scheduled::{NoticeSink, ReplyCollector, run_new_session};
use otto_agent::Event;
use otto_schedule::RunOutcome;
use otto_schedule::worker::Sink;
use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};

fn text(text: &str) -> Event {
    Event::TextDelta { text: text.into() }
}

fn usage() -> Event {
    Event::ProviderUsage {
        usage: Usage::default(),
        present: true,
        cached_input_tokens_present: false,
    }
}

fn interrupted_retry() -> Event {
    Event::ProviderRetry {
        operation_id: otto_core::model::OperationId::new("retry-test").unwrap(),
        attempt: 2,
        max_attempts: 3,
        delay: Duration::ZERO,
        reason: "connection interrupted".into(),
        interrupted_output: true,
    }
}

#[test]
fn consecutive_text_deltas_join_without_a_separator() {
    let mut collector = ReplyCollector::default();
    collector.observe(&text("Hello, "));
    collector.observe(&text("world"));
    assert_eq!(collector.reply(), "Hello, world");
}

#[test]
fn the_first_text_after_a_tool_call_starts_without_a_separator() {
    let mut collector = ReplyCollector::default();
    collector.observe(&Event::ToolCallStarted {
        operation_id: otto_core::model::OperationId::new("op-1").unwrap(),
        attempt: 1,
        tool_name: "read".into(),
        tool_call_id: "call-1".into(),
        arguments: "{}".into(),
    });
    collector.observe(&text("only text"));
    assert_eq!(collector.reply(), "only text");
}

#[test]
fn an_interrupted_retry_keeps_the_text_of_completed_provider_calls() {
    let mut collector = ReplyCollector::default();
    collector.observe(&text("first call"));
    collector.observe(&usage());
    collector.observe(&text(" partial"));
    collector.observe(&interrupted_retry());
    assert_eq!(collector.reply(), "first call");
    collector.observe(&text(" again"));
    assert_eq!(collector.reply(), "first call again");
}

#[tokio::test]
async fn a_run_in_a_new_session_returns_the_final_reply() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![assistant_text("scheduled reply", Usage::default())],
    );
    let home = workspace.path().to_string_lossy().into_owned();
    let _provider_guard = otto_assembly::fixtures::register_provider(home, provider.clone());
    let builder = Arc::new(builder(workspace.path(), sessions.path()));
    let runtime = initial_runtime(&builder);
    let outcome = run_new_session(
        builder,
        &runtime,
        "check the build",
        &CancellationToken::new(),
    )
    .await;
    assert_eq!(outcome, RunOutcome::Reply("scheduled reply".into()));
}

#[tokio::test]
async fn the_notice_sink_delivers_a_notice_and_rings_the_bell() {
    let workspace = tempfile::tempdir().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let controller = Arc::new(controller(workspace.path(), sessions.path()).await);
    let sink = NoticeSink(Arc::clone(&controller));
    sink.deliver(
        &otto_session::origin::Origin::terminal(),
        "[scheduled] stretch",
    )
    .await
    .unwrap();
    assert!(controller.take_bell());
    assert_eq!(controller.take_notices(), ["[scheduled] stretch"]);
}
