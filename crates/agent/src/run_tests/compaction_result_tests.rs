//! Compaction tests: the exact started, planned and completed payloads, the
//! split-turn and turn-prefix selections, the usage flags of a split turn and
//! the post-checkpoint input budget check.

use super::*;
use crate::{CompactionMode, CompactionPlan, CompactionReason, CompactionResult};
use otto_compaction::budget::{CompactionRequestSettings, estimate_compacted_context};
use otto_compaction::summary::SPLIT_TURN_SUMMARY_SEPARATOR;
use otto_context_estimate::estimate_unanchored_request;

pub(super) fn message(id: &str, role: Role, text: &str) -> Message {
    Message {
        id: id.into(),
        role,
        blocks: vec![Block::text(text)],
        ..Message::default()
    }
}

pub(super) async fn session_of(messages: &[(&str, Role, &str)]) -> MemorySession {
    let session = MemorySession::new();
    for (id, role, text) in messages {
        session
            .append(message(id, role.clone(), text))
            .await
            .expect("append");
    }
    session
}

/// 300 bytes, so the assistant message estimates 108 tokens.
fn long_answer() -> String {
    "long answer ".repeat(25)
}

/// `u2` and `a2` each estimate 9 tokens (6 message framing, 2 text framing,
/// 1 for one byte). Their sum, 18, is under this target, so the selection
/// walks back one group to `a1` and stops there: the retained part starts on
/// an assistant message and the user message before it becomes the turn
/// prefix.
const SPLIT_KEEP_RECENT_TOKENS: i64 = 19;

fn keep_recent_options() -> Options {
    Options {
        compaction: CompactionSettings {
            keep_recent_tokens: SPLIT_KEEP_RECENT_TOKENS,
            ..CompactionSettings::default()
        },
        ..options()
    }
}

/// Historical source `u0, a0`, turn prefix `u1`, retained `a1, u2, a2`.
async fn split_turn_session() -> MemorySession {
    let long = long_answer();
    session_of(&[
        ("u0", Role::User, "first question"),
        ("a0", Role::Assistant, "first answer"),
        ("u1", Role::User, "second question"),
        ("a1", Role::Assistant, &long),
        ("u2", Role::User, "q"),
        ("a2", Role::Assistant, "a"),
    ])
    .await
}

/// A summary response with or without usage and the cached-input flag.
pub(super) fn summary_with_usage(text: &str, usage: bool, cached: bool) -> Turn {
    let mut turn = Turn::summary(text);
    if let Ok(response) = &mut turn.outcome {
        if !usage {
            response.message.usage = None;
        }
        response.cached_input_tokens_present = cached;
    }
    turn
}

/// The estimate of the uncompacted request: `be brief`, the messages and the
/// echo tool, with no usage anchor.
pub(super) fn uncompacted_estimate(messages: &[Message]) -> i64 {
    estimate_unanchored_request(&Request {
        system_prompt: "be brief".into(),
        messages: messages.to_vec(),
        tools: EchoExecutor::default().definitions(),
        ..Request::default()
    })
}

fn compacted_estimate(summary: &str, retained: &[Message]) -> i64 {
    estimate_compacted_context(
        &CompactionRequestSettings {
            system_prompt: "be brief",
            ..CompactionRequestSettings::default()
        },
        &EchoExecutor::default().definitions(),
        summary,
        retained,
    )
}

pub(super) fn started(events: &[Event]) -> Vec<CompactionResult> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::CompactionStarted { compaction } => Some(compaction.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn planned(events: &[Event]) -> Vec<CompactionPlan> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::CompactionPlanned { plan } => Some(plan.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn completed(events: &[Event]) -> Vec<CompactionResult> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::CompactionCompleted { compaction } => Some(compaction.clone()),
            _ => None,
        })
        .collect()
}

fn summary_input(request: &Request) -> String {
    request.messages[0].text()
}

#[tokio::test]
async fn a_manual_compaction_reports_its_exact_started_planned_and_completed_payloads() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary(&structured_summary())]),
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let before = agent.session().model_messages();
    let tokens_before = uncompacted_estimate(&before);
    let mut events = Vec::new();
    let result = agent
        .compact(
            "",
            &mut |event| events.push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("compact");

    assert_eq!(
        started(&events),
        [CompactionResult {
            reason: CompactionReason::Manual,
            automatic: false,
            ..CompactionResult::default()
        }]
    );
    // keep_recent_tokens is 0, so only the latest user turn `u2, a2` stays.
    assert_eq!(
        planned(&events),
        [CompactionPlan {
            reason: CompactionReason::Manual,
            automatic: false,
            tokens_before: Some(tokens_before),
            estimated_tokens_after: Some(compacted_estimate("", &before[4..])),
            summarized_messages: 4,
            retained_messages: 2,
            mode: CompactionMode::Structured,
        }]
    );
    let latest = agent.session().latest_compaction().expect("a checkpoint");
    assert_eq!(latest.tokens_before, tokens_before);
    let expected = CompactionResult {
        checkpoint_id: latest.id.clone(),
        reason: CompactionReason::Manual,
        tokens_before: Some(tokens_before),
        estimated_tokens_after: Some(compacted_estimate(&latest.summary, &before[4..])),
        automatic: false,
        usage: Usage {
            input_tokens: 5,
            output_tokens: 7,
            cached_input_tokens: 0,
            ..Usage::default()
        },
        usage_present: true,
        cached_input_tokens_present: false,
        noop: false,
    };
    assert_eq!(result, expected);
    assert_eq!(completed(&events), [expected]);
}

#[tokio::test]
async fn a_proactive_local_compaction_reports_its_reason_as_automatic() {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary(&structured_summary())]),
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let state = crate::overflow::RunDispatchState::default();
    let request = agent.build_normal_provider_request(&state, "").request;
    let mut events = Vec::new();
    let result = agent
        .compact_locked(
            crate::compaction::Trigger::Proactive(CompactionReason::Threshold, &state, &request),
            &mut |event| events.push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("automatic compaction");

    assert_eq!(
        started(&events),
        [CompactionResult {
            reason: CompactionReason::Threshold,
            automatic: true,
            ..CompactionResult::default()
        }]
    );
    let plan = &planned(&events)[0];
    assert_eq!(
        (plan.reason, plan.automatic),
        (CompactionReason::Threshold, true)
    );
    assert_eq!(
        (result.reason, result.automatic, result.noop),
        (CompactionReason::Threshold, true, false)
    );
    assert_eq!(completed(&events), [result]);
}

#[tokio::test]
async fn a_manual_no_op_emits_a_manual_no_op_completion() {
    let agent = Agent::new(
        FakeProvider::new(Vec::new()),
        EchoExecutor::default(),
        MemorySession::new(),
        options(),
    );
    let mut events = Vec::new();
    let result = agent
        .compact(
            "",
            &mut |event| events.push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("a no-op is not an error");

    assert_eq!(
        result,
        CompactionResult {
            noop: true,
            ..CompactionResult::default()
        }
    );
    assert_eq!(
        events,
        [
            Event::CompactionStarted {
                compaction: CompactionResult {
                    reason: CompactionReason::Manual,
                    ..CompactionResult::default()
                },
            },
            Event::CompactionCompleted {
                compaction: CompactionResult {
                    reason: CompactionReason::Manual,
                    noop: true,
                    ..CompactionResult::default()
                },
            },
        ]
    );
}

#[tokio::test]
async fn a_split_turn_sends_the_history_and_the_turn_prefix_as_two_summary_requests() {
    let agent = Agent::new(
        FakeProvider::new(vec![
            Turn::summary(&structured_summary()),
            Turn::summary("turn note"),
        ]),
        EchoExecutor::default(),
        split_turn_session().await,
        keep_recent_options(),
    );
    let before = agent.session().model_messages();
    let mut events = Vec::new();
    agent
        .compact(
            "",
            &mut |event| events.push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("compact");

    assert_eq!(
        planned(&events),
        [CompactionPlan {
            reason: CompactionReason::Manual,
            automatic: false,
            tokens_before: Some(uncompacted_estimate(&before)),
            estimated_tokens_after: Some(compacted_estimate("", &before[3..])),
            summarized_messages: 3,
            retained_messages: 3,
            mode: CompactionMode::SplitTurn,
        }]
    );
    let requests = agent.provider().summary_requests();
    assert_eq!(requests.len(), 2);
    let history = summary_input(&requests[0]);
    assert!(
        history.starts_with("<summary-mode>structured</summary-mode>"),
        "{history}"
    );
    assert!(history.contains("[User]: \"first question\""), "{history}");
    assert!(!history.contains("second question"), "{history}");
    let prefix = summary_input(&requests[1]);
    assert!(
        prefix.starts_with("<summary-mode>turn-prefix</summary-mode>"),
        "{prefix}"
    );
    assert!(prefix.contains("[User]: \"second question\""), "{prefix}");
    assert!(!prefix.contains("first question"), "{prefix}");
    let summary = agent
        .session()
        .latest_compaction()
        .expect("checkpoint")
        .summary;
    let combined = format!(
        "{}{SPLIT_TURN_SUMMARY_SEPARATOR}turn note",
        structured_summary().trim()
    );
    assert!(summary.starts_with(&combined), "{summary}");
}

/// Compacts the split-turn session with the two given `(usage, cached)`
/// shapes and returns `(usage_present, cached_input_tokens_present)`.
async fn split_turn_usage_flags(history: (bool, bool), turn: (bool, bool)) -> (bool, bool) {
    let agent = Agent::new(
        FakeProvider::new(vec![
            summary_with_usage(&structured_summary(), history.0, history.1),
            summary_with_usage("turn note", turn.0, turn.1),
        ]),
        EchoExecutor::default(),
        split_turn_session().await,
        keep_recent_options(),
    );
    let result = agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("compact");
    (result.usage_present, result.cached_input_tokens_present)
}

#[tokio::test]
async fn a_split_turn_reports_cached_input_only_when_every_reported_usage_has_it() {
    // Both calls report usage with the cached-input breakdown.
    assert_eq!(
        split_turn_usage_flags((true, true), (true, true)).await,
        (true, true)
    );
    // The turn call reports no usage; the only report has the breakdown.
    assert_eq!(
        split_turn_usage_flags((true, true), (false, false)).await,
        (true, true)
    );
    // The history call reports no usage; the only report has the breakdown.
    assert_eq!(
        split_turn_usage_flags((false, false), (true, true)).await,
        (true, true)
    );
    // The only reported usage lacks the breakdown.
    assert_eq!(
        split_turn_usage_flags((true, false), (false, false)).await,
        (true, false)
    );
    // No call reports usage.
    assert_eq!(
        split_turn_usage_flags((false, false), (false, false)).await,
        (false, false)
    );
}

#[tokio::test]
async fn a_summary_without_usage_reports_no_cached_input_breakdown() {
    let agent = Agent::new(
        FakeProvider::new(vec![summary_with_usage(&structured_summary(), false, true)]),
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let result = agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("compact");
    assert_eq!(
        (
            result.usage,
            result.usage_present,
            result.cached_input_tokens_present
        ),
        (Usage::default(), false, false)
    );
    assert_eq!(
        agent
            .session()
            .latest_compaction()
            .expect("checkpoint")
            .usage,
        None
    );
}

#[tokio::test]
async fn a_first_turn_prefix_only_selection_is_summarized_in_structured_mode() {
    let long = long_answer();
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary(&structured_summary())]),
        EchoExecutor::default(),
        session_of(&[
            ("u1", Role::User, "second question"),
            ("a1", Role::Assistant, &long),
            ("u2", Role::User, "q"),
            ("a2", Role::Assistant, "a"),
        ])
        .await,
        keep_recent_options(),
    );
    let mut events = Vec::new();
    agent
        .compact(
            "",
            &mut |event| events.push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("compact");

    let plan = &planned(&events)[0];
    assert_eq!(
        (plan.summarized_messages, plan.retained_messages, plan.mode),
        (1, 3, CompactionMode::Structured)
    );
    let requests = agent.provider().summary_requests();
    assert_eq!(requests.len(), 1);
    let input = summary_input(&requests[0]);
    assert!(
        input.starts_with("<summary-mode>structured</summary-mode>"),
        "{input}"
    );
    assert!(input.contains("[User]: \"second question\""), "{input}");
    let summary = agent
        .session()
        .latest_compaction()
        .expect("checkpoint")
        .summary;
    assert!(
        summary.starts_with(structured_summary().trim()),
        "{summary}"
    );
}

#[tokio::test]
async fn a_turn_prefix_after_a_checkpoint_is_appended_to_the_previous_summary() {
    let long = long_answer();
    let session = session_of(&[
        ("u0", Role::User, "old question"),
        ("a0", Role::Assistant, "old answer"),
        ("u1", Role::User, "second question"),
        ("a1", Role::Assistant, &long),
    ])
    .await;
    session
        .append_compaction(otto_transcript::CompactionCheckpoint {
            summary: structured_summary(),
            first_kept_entry_id: "u1".into(),
            created_at: clock(),
            ..otto_transcript::CompactionCheckpoint::default()
        })
        .await
        .expect("previous checkpoint");
    for (id, role, text) in [("u2", Role::User, "q"), ("a2", Role::Assistant, "a")] {
        session
            .append(message(id, role, text))
            .await
            .expect("append");
    }
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary("turn note")]),
        EchoExecutor::default(),
        session,
        keep_recent_options(),
    );
    let mut events = Vec::new();
    agent
        .compact(
            "",
            &mut |event| events.push(event),
            &CancellationToken::new(),
        )
        .await
        .expect("compact");

    let plan = &planned(&events)[0];
    assert_eq!(
        (plan.summarized_messages, plan.retained_messages, plan.mode),
        (1, 3, CompactionMode::TurnPrefix)
    );
    let requests = agent.provider().summary_requests();
    assert_eq!(requests.len(), 1);
    let input = summary_input(&requests[0]);
    assert!(
        input.starts_with("<summary-mode>turn-prefix</summary-mode>"),
        "{input}"
    );
    assert!(input.contains("[User]: \"second question\""), "{input}");
    let summary = agent
        .session()
        .latest_compaction()
        .expect("checkpoint")
        .summary;
    let combined = format!(
        "{}{SPLIT_TURN_SUMMARY_SEPARATOR}turn note",
        structured_summary().trim()
    );
    assert!(summary.starts_with(&combined), "{summary}");
}

#[tokio::test]
async fn previous_checkpoint_file_details_are_carried_into_the_next_checkpoint() {
    let session = seeded_session().await;
    session
        .append_compaction(otto_transcript::CompactionCheckpoint {
            summary: structured_summary(),
            first_kept_entry_id: "u2".into(),
            details: otto_transcript::CompactionDetails {
                read_files: vec!["src/parser.rs".into()],
                modified_files: vec!["src/lexer.rs".into()],
                ..otto_transcript::CompactionDetails::default()
            },
            created_at: clock(),
            ..otto_transcript::CompactionCheckpoint::default()
        })
        .await
        .expect("previous checkpoint");
    for (id, role, text) in [("u3", Role::User, "q"), ("a3", Role::Assistant, "a")] {
        session
            .append(message(id, role, text))
            .await
            .expect("append");
    }
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary(&structured_summary())]),
        EchoExecutor::default(),
        session,
        options(),
    );
    agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("compact");

    let details = agent
        .session()
        .latest_compaction()
        .expect("checkpoint")
        .details;
    assert_eq!(details.read_files, ["src/parser.rs"]);
    assert_eq!(details.modified_files, ["src/lexer.rs"]);
}

#[tokio::test]
async fn recalled_session_output_is_replaced_before_it_reaches_the_summarizer() {
    let session = MemorySession::new();
    for message in [
        message("u0", Role::User, "look it up"),
        Message {
            id: "a0".into(),
            role: Role::Assistant,
            blocks: vec![Block {
                block_type: BlockType::ToolCall,
                tool_call_id: "call-0".into(),
                tool_name: otto_transcript::recall::TOOL_NAME.into(),
                arguments: Some(raw(r#"{"query":"plan"}"#)),
                ..Block::default()
            }],
            ..Message::default()
        },
        Message {
            id: "t0".into(),
            role: Role::Tool,
            blocks: vec![Block {
                block_type: BlockType::ToolResult,
                tool_call_id: "call-0".into(),
                tool_name: otto_transcript::recall::TOOL_NAME.into(),
                text: "recalled earlier note".into(),
                ..Block::default()
            }],
            ..Message::default()
        },
        message("a1", Role::Assistant, "found it"),
        message("u1", Role::User, "continue"),
        message("a2", Role::Assistant, "continuing"),
    ] {
        session.append(message).await.expect("append");
    }
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary(&structured_summary())]),
        EchoExecutor::default(),
        session,
        options(),
    );
    agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("compact");

    let input = summary_input(&agent.provider().summary_requests()[0]);
    assert!(
        input.contains(
            "[Tool result]: name=\"session_recall\" id=\"call-0\" error=false \
             content=\"Historical session recall output omitted.\""
        ),
        "{input}"
    );
    assert!(!input.contains("recalled earlier note"), "{input}");
    assert!(
        input.contains("[Assistant tool call]: name=\"session_recall\" id=\"call-0\""),
        "{input}"
    );
}

/// A structured summary of about 30 KB, so the checkpoint alone costs about
/// 10,000 estimated tokens: more than the summary request.
fn large_structured_summary() -> String {
    REQUIRED_SUMMARY_HEADINGS
        .iter()
        .map(|heading| format!("{heading}\n{}\n", "detail ".repeat(430)))
        .collect::<Vec<_>>()
        .join("\n")
}

async fn compact_with_window(
    hard_input_window: i64,
    reserve_tokens: i64,
) -> Result<CompactionResult, AgentError> {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary(&large_structured_summary())]),
        EchoExecutor::default(),
        seeded_session().await,
        Options {
            compaction: CompactionSettings {
                hard_input_window,
                reserve_tokens,
                ..CompactionSettings::default()
            },
            ..options()
        },
    );
    agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
}

#[tokio::test]
async fn the_complete_checkpoint_may_fill_but_not_exceed_the_input_budget() {
    let unbounded = compact_with_window(1_000_000, 0)
        .await
        .expect("an unbounded window accepts the checkpoint");
    let after = unbounded.estimated_tokens_after.expect("a local estimate");

    // The budget is the hard window minus the reserve. Equal to the estimate
    // is accepted.
    let exact = compact_with_window(after + 100, 100)
        .await
        .expect("a checkpoint equal to the budget fits");
    assert_eq!(exact.estimated_tokens_after, Some(after));

    // One token over the budget is rejected before the append.
    let error = compact_with_window(after + 100, 101)
        .await
        .expect_err("a checkpoint over the budget is rejected");
    assert_eq!(
        error.to_string(),
        "invalid compaction summary: complete checkpoint and retained messages exceed the \
         available input budget"
    );
}
