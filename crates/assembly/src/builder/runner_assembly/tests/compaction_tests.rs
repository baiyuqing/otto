//! Manual compaction of a runner built for a real OpenAI-compatible client
//! that talks to a loopback server: the build passes the client's request
//! sizer, the runtime's compaction settings and the runtime's turn budget.

use super::*;
use crate::fixtures::scripted_provider::{Script, manual_compaction, serve_trusted, summary_reply};
use otto_config::resolve::CompactionRuntime;
use otto_core::budget::{BudgetKind, Exceeded};
use otto_core::model::Role;
use otto_turn_limits::budget::{BudgetPolicy, Limit};
use std::sync::atomic::AtomicUsize;

/// A runtime of the fixture configuration whose provider is the loopback
/// server of `script`. Returns it with the received request bodies.
fn loopback_runtime(builder: &Builder, script: Script) -> (Runtime, Arc<Mutex<Vec<String>>>) {
    let (endpoint, requests) = serve_trusted(script);
    let mut runtime = runtime(builder);
    runtime.base_url = endpoint.base_url().to_owned();
    runtime.endpoint = Some(endpoint);
    let manual = manual_compaction();
    runtime.compaction = CompactionRuntime {
        auto: manual.auto,
        hard_input_window: manual.hard_input_window,
        working_window: manual.working_window,
        reserve_tokens: manual.reserve_tokens,
        keep_recent_tokens: manual.keep_recent_tokens,
        ..CompactionRuntime::default()
    };
    (runtime, requests)
}

/// A structured summary reply that also reports 3 input and 2 output tokens.
fn summary_with_usage(note: &str) -> String {
    let reply = summary_reply(note);
    reply.replace(
        "data: [DONE]",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2}}\n\n\
         data: [DONE]",
    )
}

fn message(role: Role, text: &str) -> Message {
    Message {
        role,
        blocks: vec![Block::text(text)],
        created_at: Utc::now(),
        ..Message::default()
    }
}

/// `u0, a0, u1, a1, u2, a2` where `a1` is 300 bytes. With
/// `keep_recent_tokens` 19 the retained part starts at `a1`, so `u1` is a
/// turn prefix summarized by a second request after the history `u0, a0`.
async fn split_turn_session(builder: &Builder, id: &str) -> SharedSession {
    let session = session(builder, id);
    for (role, text) in [
        (Role::User, "first question".to_string()),
        (Role::Assistant, "first answer".to_string()),
        (Role::User, "second question".to_string()),
        (Role::Assistant, "long answer ".repeat(25)),
        (Role::User, "q".to_string()),
        (Role::Assistant, "a".to_string()),
    ] {
        session.append(message(role, &text)).await.expect("append");
    }
    session
}

/// The runtime's compaction settings and the client's request sizer reach
/// the agent: a manual compaction of two turns writes a checkpoint.
#[tokio::test]
async fn a_manual_compaction_with_a_real_client_writes_a_checkpoint() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let (runtime, requests) = loopback_runtime(
        &builder,
        Script {
            replies: vec![summary_reply("the summary")],
            served: Arc::new(AtomicUsize::new(0)),
        },
    );
    let session = session(&builder, "session-compaction");
    for (role, text) in [
        (Role::User, "first question"),
        (Role::Assistant, "first answer"),
        (Role::User, "second question"),
        (Role::Assistant, "second answer"),
    ] {
        session.append(message(role, text)).await.expect("append");
    }
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    let mut sink = |_| {};
    let result = runner
        .compact("", &mut sink, &CancellationToken::new())
        .await
        .expect("compaction succeeds");
    assert!(!result.noop);
    let checkpoint = session.latest_compaction().expect("checkpoint");
    assert_eq!(result.checkpoint_id, checkpoint.id);
    assert!(
        checkpoint.summary.contains("the summary"),
        "{}",
        checkpoint.summary
    );
    assert_eq!(requests.lock().unwrap().len(), 1);
    runner.close();
    session.close_resources().await;
}

/// A split-turn compaction sends two summary requests. With a one-token
/// runtime budget, the 5 tokens charged for the first request make the
/// budget check before the second request fail.
#[tokio::test]
async fn a_manual_compaction_stops_at_the_runtime_token_budget() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let (mut runtime, requests) = loopback_runtime(
        &builder,
        Script {
            replies: vec![summary_with_usage("history"), summary_reply("turn note")],
            served: Arc::new(AtomicUsize::new(0)),
        },
    );
    runtime.compaction.keep_recent_tokens = 19;
    runtime.budget = BudgetPolicy {
        max_tokens: Limit::from_count(1),
        ..BudgetPolicy::default()
    };
    let session = split_turn_session(&builder, "session-compaction-budget").await;
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    let mut sink = |_| {};
    let result = runner
        .compact("", &mut sink, &CancellationToken::new())
        .await;
    let Err(AgentError::BudgetExceeded(exceeded)) = result else {
        panic!("expected the token budget to stop compaction, got {result:?}");
    };
    assert_eq!(
        exceeded,
        Exceeded {
            kind: BudgetKind::Tokens,
            limit: std::num::NonZeroU64::new(1).unwrap(),
            used: 5,
        }
    );
    assert_eq!(requests.lock().unwrap().len(), 1);
    assert!(session.latest_compaction().is_none());
    runner.close();
    session.close_resources().await;
}

/// The same split-turn compaction under the default budget sends both
/// summary requests and writes a checkpoint, so the stop above comes from
/// the runtime budget alone.
#[tokio::test]
async fn a_split_turn_compaction_under_the_default_budget_sends_two_requests() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let (mut runtime, requests) = loopback_runtime(
        &builder,
        Script {
            replies: vec![summary_with_usage("history"), summary_reply("turn note")],
            served: Arc::new(AtomicUsize::new(0)),
        },
    );
    runtime.compaction.keep_recent_tokens = 19;
    let session = split_turn_session(&builder, "session-compaction-split").await;
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    let mut sink = |_| {};
    let result = runner
        .compact("", &mut sink, &CancellationToken::new())
        .await
        .expect("compaction succeeds");
    assert!(!result.noop);
    assert_eq!(requests.lock().unwrap().len(), 2);
    runner.close();
    session.close_resources().await;
}
