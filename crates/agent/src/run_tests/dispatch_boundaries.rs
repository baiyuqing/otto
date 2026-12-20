//! Run-loop tests: the exact trigger boundaries of proactive, idle and
//! overflow-retry compaction, and the no-op completion events.

use super::*;
use crate::{CompactionReason, CompactionResult};

fn windows(hard: i64, working: i64) -> CompactionSettings {
    CompactionSettings {
        auto: true,
        hard_input_window: hard,
        working_window: working,
        reserve_tokens: 0,
        keep_recent_tokens: 0,
    }
}

/// The user prompt of every turn here. It is large enough that the requests
/// after a compaction stay above the summary request, which must fit under
/// the hard trigger for the compaction to run.
fn prompt() -> String {
    "q".repeat(20_000)
}

/// The estimate of the first ordinary request `run(&prompt())` builds on
/// `session`, measured on an agent that never compacts.
async fn first_request_estimate(session: MemorySession) -> i64 {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::text("ok")]),
        EchoExecutor::default(),
        session,
        options(),
    );
    agent
        .run(&prompt(), &mut |_| {}, &CancellationToken::new())
        .await
        .expect("probe run");
    let request = agent.provider().normal_requests()[0].clone();
    otto_context_estimate::estimate_request(&request, None)
}

/// `seeded_session` whose last assistant message finished 61 minutes before
/// the test clock, so the provider prompt cache counts as expired.
async fn idle_seeded_session() -> MemorySession {
    let mut messages = seeded_session().await.messages();
    messages.last_mut().expect("assistant").created_at = clock() - chrono::TimeDelta::minutes(61);
    let session = MemorySession::new();
    for message in messages {
        session.append(message).await.expect("append");
    }
    session
}

struct Outcome {
    result: Result<(), AgentError>,
    events: Vec<Event>,
    summaries: usize,
    normal: Vec<Request>,
    latest: Option<otto_transcript::CompactionMetadata>,
}

async fn run_with(
    session: MemorySession,
    compaction: CompactionSettings,
    turns: Vec<Turn>,
    executor: EchoExecutor,
    prompt: &str,
) -> Outcome {
    let agent = Agent::new(
        FakeProvider::new(turns),
        executor,
        session,
        Options {
            compaction,
            ..options()
        },
    );
    let mut events = Vec::new();
    let result = agent
        .run(
            prompt,
            &mut |event| events.push(event),
            &CancellationToken::new(),
        )
        .await;
    Outcome {
        result,
        events,
        summaries: agent.provider().summary_requests().len(),
        normal: agent.provider().normal_requests(),
        latest: agent.session().latest_compaction(),
    }
}

fn completed(events: &[Event]) -> Vec<CompactionResult> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::CompactionCompleted { compaction } => Some(compaction.clone()),
            _ => None,
        })
        .collect()
}

fn estimate_of(request: &Request, outcome: &Outcome) -> i64 {
    otto_context_estimate::estimate_request(request, outcome.latest.as_ref())
}

#[tokio::test]
async fn an_estimate_equal_to_the_soft_trigger_does_not_compact() {
    let estimate = first_request_estimate(seeded_session().await).await;
    let outcome = run_with(
        seeded_session().await,
        windows(1_000_000, estimate),
        vec![Turn::summary(&structured_summary()), Turn::text("ok")],
        EchoExecutor::default(),
        &prompt(),
    )
    .await;
    outcome.result.expect("run");
    assert_eq!(outcome.summaries, 0, "estimate {estimate}");
    assert_eq!(outcome.normal.len(), 1);
}

#[tokio::test]
async fn an_idle_estimate_equal_to_half_the_soft_trigger_does_not_compact() {
    let estimate = first_request_estimate(idle_seeded_session().await).await;
    let outcome = run_with(
        idle_seeded_session().await,
        windows(1_000_000, 2 * estimate),
        vec![Turn::summary(&structured_summary()), Turn::text("ok")],
        EchoExecutor::default(),
        &prompt(),
    )
    .await;
    outcome.result.expect("run");
    assert_eq!(outcome.summaries, 0, "estimate {estimate}");
    assert_eq!(completed(&outcome.events), Vec::new());
}

/// The estimate of the request sent right after a proactive compaction, with
/// the hard window at `hard`.
async fn estimate_after_proactive_compaction(hard: i64) -> i64 {
    let outcome = run_with(
        seeded_session().await,
        windows(hard, 1),
        vec![Turn::summary(&structured_summary()), Turn::text("ok")],
        EchoExecutor::default(),
        &prompt(),
    )
    .await;
    outcome.result.as_ref().expect("probe run");
    assert_eq!(outcome.summaries, 1);
    estimate_of(&outcome.normal[0], &outcome)
}

#[tokio::test]
async fn a_compacted_request_equal_to_the_hard_trigger_is_sent() {
    let probe = estimate_after_proactive_compaction(1_000_000).await;
    let estimate = estimate_after_proactive_compaction(probe).await;
    assert_eq!(estimate, probe, "the estimate depends on the hard window");
    let outcome = run_with(
        seeded_session().await,
        windows(estimate, 1),
        vec![Turn::summary(&structured_summary()), Turn::text("ok")],
        EchoExecutor::default(),
        &prompt(),
    )
    .await;
    outcome
        .result
        .expect("a request at the hard trigger is sent");
    assert_eq!(outcome.normal.len(), 1);
}

/// Runs a turn whose first step compacts and calls `echo` with a large
/// result; the second step estimate is above the soft trigger again.
async fn run_tool_turn(hard: i64) -> Outcome {
    run_with(
        seeded_session().await,
        windows(hard, 1),
        vec![
            Turn::summary(&structured_summary()),
            Turn::tool_call("c1", r#"{"value":1}"#),
            Turn::text("ok"),
        ],
        EchoExecutor {
            content: Some("z".repeat(4_000)),
            persisted: None,
        },
        &prompt(),
    )
    .await
}

#[tokio::test]
async fn after_the_proactive_attempt_a_request_equal_to_the_hard_trigger_is_sent() {
    let probe = run_tool_turn(1_000_000).await;
    probe.result.as_ref().expect("probe run");
    assert_eq!(probe.normal.len(), 2);
    let second = estimate_of(&probe.normal[1], &probe);
    let outcome = run_tool_turn(second).await;
    assert_eq!(outcome.summaries, 1);
    assert_eq!(
        outcome.normal.len(),
        2,
        "second estimate {second}: {:?}",
        outcome.result
    );
    assert_eq!(estimate_of(&outcome.normal[1], &outcome), second);
    outcome
        .result
        .expect("a request at the hard trigger is sent");

    let over = run_tool_turn(second - 1).await;
    let error = over.result.expect_err("one token over the hard trigger");
    assert_eq!(
        error.to_string(),
        crate::overflow::AUTOMATIC_COMPACTION_ATTEMPT_USED_MESSAGE
    );
    assert_eq!(over.normal.len(), 1);
}

/// Runs a turn whose first request overflows, compacts and retries, with the
/// soft trigger out of reach.
async fn run_overflow_turn(hard: i64) -> Outcome {
    run_with(
        seeded_session().await,
        windows(hard, 1_000_000),
        vec![
            Turn::overflow(),
            Turn::summary(&structured_summary()),
            Turn::text("ok"),
        ],
        EchoExecutor::default(),
        &prompt(),
    )
    .await
}

#[tokio::test]
async fn an_overflow_retry_at_or_below_the_hard_trigger_is_sent() {
    let below = run_overflow_turn(1_000_000).await;
    below
        .result
        .as_ref()
        .expect("a retry under the hard trigger");
    assert_eq!(below.normal.len(), 2);
    let retry = estimate_of(&below.normal[1], &below);
    assert!(retry < 1_000_000);

    let equal = run_overflow_turn(retry).await;
    assert_eq!(equal.normal.len(), 2, "retry {retry}: {:?}", equal.result);
    assert_eq!(estimate_of(&equal.normal[1], &equal), retry);
    equal.result.expect("a retry at the hard trigger is sent");
}

#[tokio::test]
async fn a_failed_retry_that_is_not_an_overflow_returns_its_own_error() {
    let outcome = run_with(
        seeded_session().await,
        CompactionSettings {
            auto: true,
            ..CompactionSettings::default()
        },
        vec![
            Turn::overflow(),
            Turn::summary(&structured_summary()),
            Turn::failure("upstream unavailable"),
        ],
        EchoExecutor::default(),
        &prompt(),
    )
    .await;
    let error = outcome.result.expect_err("the retry fails");
    assert!(
        matches!(
            &error,
            AgentError::Provider(ProviderError::Other(message)) if message == "upstream unavailable"
        ),
        "{error:?}"
    );
    assert_eq!(outcome.normal.len(), 2);
}

#[tokio::test]
async fn a_proactive_compaction_with_nothing_to_compact_reports_a_no_op() {
    let outcome = run_with(
        seeded_session().await,
        CompactionSettings {
            keep_recent_tokens: 1_000_000,
            ..windows(1_000_000, 1)
        },
        vec![Turn::text("ok")],
        EchoExecutor::default(),
        &prompt(),
    )
    .await;
    outcome.result.expect("the request is sent uncompacted");
    assert_eq!(
        completed(&outcome.events),
        [CompactionResult {
            reason: CompactionReason::Threshold,
            automatic: true,
            noop: true,
            ..CompactionResult::default()
        }]
    );
    assert!(
        !outcome
            .events
            .iter()
            .any(|event| matches!(event, Event::CompactionWarning { .. }))
    );
    assert_eq!(outcome.normal.len(), 1);
}

#[tokio::test]
async fn an_overflow_with_nothing_to_compact_reports_an_automatic_overflow_no_op() {
    let outcome = run_with(
        seeded_session().await,
        CompactionSettings {
            auto: true,
            keep_recent_tokens: 1_000_000,
            ..CompactionSettings::default()
        },
        vec![Turn::overflow()],
        EchoExecutor::default(),
        &prompt(),
    )
    .await;
    outcome.result.expect_err("the overflow is reported");
    assert_eq!(
        completed(&outcome.events),
        [CompactionResult {
            reason: CompactionReason::Overflow,
            automatic: true,
            noop: true,
            ..CompactionResult::default()
        }]
    );
}
