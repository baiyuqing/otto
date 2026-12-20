//! The approval reviewer a build registers for a session with an id, and the
//! review context it starts from.

use super::*;
use otto_approval::reviewer::{INCOMPLETE_EVIDENCE, ReviewContext};
use otto_core::approval::{
    Authority, Kind as ApprovalKind, ReviewAssessment, ReviewOutcome, RiskLevel, Scope, Subject,
    UserAuthorization,
};

const ASSESSMENT: &str = r#"{"risk":"low","user_authorization":"high","outcome":"allow","reason":"The user asked for this read."}"#;

/// An approval request for a read-only command, created by a separate store.
pub(super) fn approval_request() -> otto_core::approval::Request {
    let service = otto_approval::Service::in_memory().expect("approval store");
    service
        .create(otto_approval::Proposal {
            kind: ApprovalKind::Authorization,
            authority: Authority::Boundary,
            scope: Scope {
                workspace: "/review-fixture".into(),
                session_id: "root".into(),
                task_id: String::new(),
                run_id: String::new(),
            },
            subject: Subject {
                source: "sandbox".into(),
                id: "exact-call".into(),
                version: "1".into(),
                tool_call_id: "call-1".into(),
                details: r#"{"command":"cat notes.txt"}"#.into(),
            },
            title: "Read notes".into(),
            reason: "Requested fixture operation".into(),
            persistent: false,
            blocking: true,
            expires_at: None,
        })
        .expect("create request")
}

fn trusted_context() -> ReviewContext {
    let mut context = ReviewContext {
        trusted_user_messages: vec!["Read notes.txt.".into()],
        policy_digest: "fixed-instructions-v1".into(),
        ..ReviewContext::default()
    };
    context.refresh_digest();
    context
}

/// The registered reviewer asks the provider with the runtime's model and
/// thinking setting and returns the parsed assessment.
#[tokio::test]
async fn the_session_reviewer_asks_with_the_runtime_model_and_thinking() {
    let dir = tempfile::tempdir().expect("temp dir");
    let builder = builder(dir.path());
    let provider = answering(ASSESSMENT);
    let _guard = crate::fixtures::register_provider(builder.home.clone(), provider.clone());
    let mut runtime = runtime(&builder);
    runtime.thinking = "medium".into();
    let session = session(&builder, "session-review");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    let reviewer = runner
        .review_provider
        .clone()
        .expect("a session with an id has a reviewer");

    let assessment = reviewer
        .assess(
            &approval_request(),
            &trusted_context(),
            &CancellationToken::new(),
        )
        .await
        .expect("assessment");
    assert_eq!(
        assessment,
        ReviewAssessment {
            risk: RiskLevel::Low,
            user_authorization: UserAuthorization::High,
            outcome: ReviewOutcome::Allow,
            reason: "The user asked for this read.".into(),
        }
    );
    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].model, "gpt-alpha");
    assert_eq!(requests[0].thinking, "medium");
    runner.close();
    session.close_resources().await;
}

/// A new session's review context holds the workspace instructions and no
/// marker of missing evidence.
#[tokio::test]
async fn a_new_session_review_context_holds_the_workspace_instructions() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("AGENTS.md"), "Run the unit tests first.\n")
        .expect("instructions");
    let builder = builder(dir.path());
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("unused"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-context");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    let context = runner.review_context.lock().await.clone();
    assert_eq!(context.instructions.len(), 1, "{:?}", context.instructions);
    assert!(
        context.instructions[0].contains("Run the unit tests first."),
        "{:?}",
        context.instructions
    );
    assert!(context.trusted_user_messages.is_empty());
    runner.close();
    session.close_resources().await;
}

/// A session that already has messages but no recorded review context has
/// incomplete evidence, so its context says so after the instructions.
#[tokio::test]
async fn a_resumed_session_without_a_review_context_is_marked_incomplete() {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("AGENTS.md"), "Run the unit tests first.\n")
        .expect("instructions");
    let builder = builder(dir.path());
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("unused"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-resumed");
    session
        .append(crate::fixtures::user("an earlier question"))
        .await
        .expect("append");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");

    let context = runner.review_context.lock().await.clone();
    assert_eq!(context.instructions.len(), 2, "{:?}", context.instructions);
    assert!(context.instructions[0].contains("Run the unit tests first."));
    assert_eq!(context.instructions[1], INCOMPLETE_EVIDENCE);
    runner.close();
    session.close_resources().await;
}
