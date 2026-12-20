//! Runner composition from resolved configuration: the options of the main
//! agent and of the approval reviewer, the review context, the workspace
//! context executor, automatic memory, session hooks, compaction and goal
//! child linkage. The builder and provider doubles shared by those tests are
//! here, with the tests of the memory timing observer.

use super::*;
use otto_subagent::doubles::{FakeProvider, assistant_text, match_any};

mod compaction_tests;
mod context_tests;
mod diagnostics_tests;
mod goal_tests;
mod hooks_tests;
mod memory_tests;
mod options_tests;
mod review_tests;

/// A builder over the fixture configuration (provider `alpha`, model
/// `gpt-alpha`) whose home and workspace are `root`.
fn builder(root: &Path) -> Builder {
    crate::fixtures::builder(root, &root.join("sessions"))
}

/// The runtime the fixture configuration resolves to at startup.
fn runtime(builder: &Builder) -> Runtime {
    crate::fixtures::initial_runtime(builder)
}

/// A provider that answers every request with `text`.
fn answering(text: &str) -> Arc<FakeProvider> {
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text(text, Usage::default())]);
    provider
}

/// An in-memory session with id `id` in the workspace of `builder`.
fn session(builder: &Builder, id: &str) -> SharedSession {
    SharedSession::memory(Header {
        id: id.into(),
        workspace: builder.workspace_path.clone(),
        ..Header::default()
    })
}

/// Whether `id` has the form of [`new_operation_id`]: `op_` and 32 lowercase
/// hex characters. The default generator of `Options` yields `op_1`, `op_2`.
fn is_fresh_operation_id(id: &str) -> bool {
    id.strip_prefix("op_").is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

async fn run(runner: &Runner, text: &str) -> Result<Vec<Event>, AgentError> {
    let mut events = Vec::new();
    let mut sink = |event| events.push(event);
    runner
        .run(text, &mut sink, &CancellationToken::new())
        .await
        .map(|()| events)
}

#[test]
fn the_memory_timing_observer_logs_the_stage_outcome_and_duration() {
    use otto_agent::memory::{MemoryOutcome, MemoryStage};
    let log = crate::fixtures::CapturedLog::default();
    let observe = memory_timing_observer(log.logger());
    observe(
        MemoryStage::Recall,
        MemoryOutcome::Success,
        Some(Duration::from_millis(1500)),
    );
    let text = log.text();
    assert!(text.contains("automatic_memory_operation"), "{text}");
    assert!(text.contains("stage=recall"), "{text}");
    assert!(text.contains("outcome=success"), "{text}");
    assert!(text.contains("duration_seconds=1.5"), "{text}");
}

#[test]
fn the_memory_timing_observer_logs_no_duration_for_a_skipped_operation() {
    use otto_agent::memory::{MemoryOutcome, MemoryStage};
    let log = crate::fixtures::CapturedLog::default();
    let observe = memory_timing_observer(log.logger());
    observe(
        MemoryStage::Render,
        MemoryOutcome::Skipped,
        Some(Duration::from_millis(1500)),
    );
    let text = log.text();
    assert!(text.contains("stage=render"), "{text}");
    assert!(text.contains("outcome=skipped"), "{text}");
    assert!(!text.contains("duration_seconds"), "{text}");
}
