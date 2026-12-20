//! User authorization records of a runner with an approval scope: an
//! installed review context, and the 64 KiB bound on the recorded evidence.

use super::*;
use otto_approval::reviewer::{INCOMPLETE_EVIDENCE, MAX_INPUT_BYTES, ReviewContext};
use otto_subagent::doubles::FakeProvider;

/// A scripted runner whose approvals are scoped to session `root`, with the
/// policy digest a build installs.
async fn runner_with_approvals() -> Runner {
    let mut runner = Runner::scripted(
        SharedSession::memory(Header::default()),
        FakeProvider::new() as Arc<dyn Provider + Send + Sync>,
        Arc::new(otto_subagent::tasks::Tasks::new()),
    );
    runner.approvals = Some((
        Arc::new(otto_approval::Service::in_memory().expect("approval store")),
        otto_core::approval::Scope {
            workspace: "/authorization-fixture".into(),
            session_id: "root".into(),
            task_id: String::new(),
            run_id: String::new(),
        },
    ));
    runner.review_context.lock().await.policy_digest = "policy-v1".into();
    runner
}

#[tokio::test]
async fn an_installed_context_keeps_the_current_policy_digest() {
    let runner = runner_with_approvals().await;
    let installed = ReviewContext {
        trusted_user_messages: vec!["Deploy only to staging.".into()],
        instructions: vec!["Ask before production changes.".into()],
        policy_digest: "ignored-by-install".into(),
        ..ReviewContext::default()
    };
    runner
        .install_authorization_context(installed.clone())
        .await
        .expect("install");

    let mut expected = installed;
    expected.policy_digest = "policy-v1".into();
    expected.refresh_digest();
    assert!(!expected.evidence_digest.is_empty());
    let current = runner.review_context.lock().await.clone();
    assert_eq!(
        serde_json::to_value(&current).expect("encode"),
        serde_json::to_value(&expected).expect("encode")
    );
}

/// The serialized size the recorded context has, before its digest is
/// refreshed, when `text` is the one trusted message.
async fn recorded_size(runner: &Runner, text: &str) -> usize {
    let mut context = runner.review_context.lock().await.clone();
    context.trusted_user_messages.push(text.to_owned());
    serde_json::to_string(&context).expect("encode").len()
}

/// A text of ASCII letters whose recorded context is exactly `size` bytes.
async fn text_recording_exactly(runner: &Runner, size: usize) -> String {
    let probe = "a".repeat(1000);
    let base = recorded_size(runner, &probe).await;
    let text = "a".repeat(1000 + size - base);
    assert_eq!(recorded_size(runner, &text).await, size);
    text
}

#[tokio::test]
async fn evidence_of_exactly_the_input_limit_is_kept() {
    let runner = runner_with_approvals().await;
    let text = text_recording_exactly(&runner, MAX_INPUT_BYTES).await;
    runner
        .record_user_authorization(&text)
        .await
        .expect("record");

    let current = runner.review_context.lock().await.clone();
    assert_eq!(current.trusted_user_messages, vec![text]);
    assert!(
        current.instructions.is_empty(),
        "{:?}",
        current.instructions
    );
}

#[tokio::test]
async fn evidence_one_byte_over_the_input_limit_is_replaced_by_the_incomplete_marker() {
    let runner = runner_with_approvals().await;
    let text = text_recording_exactly(&runner, MAX_INPUT_BYTES + 1).await;
    runner
        .record_user_authorization(&text)
        .await
        .expect("record");

    let current = runner.review_context.lock().await.clone();
    assert!(current.trusted_user_messages.is_empty());
    assert_eq!(current.instructions, vec![INCOMPLETE_EVIDENCE.to_string()]);
}

#[tokio::test]
async fn evidence_under_the_input_limit_is_kept() {
    let runner = runner_with_approvals().await;
    runner
        .record_user_authorization("Deploy only to staging.")
        .await
        .expect("record");

    let current = runner.review_context.lock().await.clone();
    assert_eq!(
        current.trusted_user_messages,
        vec!["Deploy only to staging.".to_string()]
    );
}
