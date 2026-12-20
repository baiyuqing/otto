//! `Runner::approval_dialogue`: an isolated agent over the runner's provider
//! and diagnostics, configured from the runtime it is given.

use super::*;
use otto_core::model::Role;
use otto_turn_limits::budget::BudgetPolicy;

fn review_runtime() -> Runtime {
    Runtime {
        model: "review-model".into(),
        provider_type: "openai-compatible".into(),
        thinking: "high".into(),
        ..Runtime::default()
    }
}

fn runner_with_diagnostics(
    provider: &Arc<FakeProvider>,
    diagnostics: &Arc<RecordingDiagnostics>,
) -> Runner {
    Runner::scripted_with_budget(
        SharedSession::memory(Header::default()),
        Arc::clone(provider) as Arc<dyn Provider + Send + Sync>,
        Arc::new(Tasks::new()),
        Vec::new(),
        BudgetPolicy::default(),
        Some(Arc::clone(diagnostics) as Arc<dyn otto_core::diagnostics::Diagnostics>),
    )
}

#[tokio::test]
async fn the_approval_dialogue_returns_the_last_assistant_answer() {
    let provider = answering("Approve reading notes.txt.");
    let diagnostics = Arc::new(RecordingDiagnostics::default());
    let runner = runner_with_diagnostics(&provider, &diagnostics);
    let answer = runner
        .approval_dialogue(
            "May the agent read notes.txt?",
            Vec::new(),
            &review_runtime(),
            "You decide approval requests.".into(),
            &[],
            &CancellationToken::new(),
        )
        .await
        .expect("an answered dialogue succeeds");

    assert_eq!(answer, "Approve reading notes.txt.");
    assert!(
        runner.session().messages().is_empty(),
        "the dialogue transcript is isolated from the session"
    );
}

#[tokio::test]
async fn the_approval_dialogue_redacts_the_configured_values_from_its_answer() {
    let provider = answering("The token hidden-fixture-value is visible.");
    let diagnostics = Arc::new(RecordingDiagnostics::default());
    let runner = runner_with_diagnostics(&provider, &diagnostics);
    let answer = runner
        .approval_dialogue(
            "Summarize the request.",
            Vec::new(),
            &review_runtime(),
            "You decide approval requests.".into(),
            &["hidden-fixture-value".into()],
            &CancellationToken::new(),
        )
        .await
        .expect("an answered dialogue succeeds");

    assert!(!answer.contains("hidden-fixture-value"), "{answer}");
    assert!(answer.starts_with("The token "), "{answer}");
    assert!(answer.ends_with(" is visible."), "{answer}");
}

/// The dialogue request carries the runtime's model and thinking setting and
/// the given system prompt, and its user message is stamped with the time.
#[tokio::test]
async fn the_approval_dialogue_request_uses_the_runtime_and_the_given_prompt() {
    let provider = answering("Ask the user.");
    let diagnostics = Arc::new(RecordingDiagnostics::default());
    let runner = runner_with_diagnostics(&provider, &diagnostics);
    let before = Utc::now();
    runner
        .approval_dialogue(
            "May the agent push?",
            Vec::new(),
            &review_runtime(),
            "You decide approval requests.".into(),
            &[],
            &CancellationToken::new(),
        )
        .await
        .expect("an answered dialogue succeeds");
    let after = Utc::now();

    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.model, "review-model");
    assert_eq!(request.thinking, "high");
    assert!(
        request
            .system_prompt
            .starts_with("You decide approval requests."),
        "{}",
        request.system_prompt
    );
    let user = request
        .messages
        .iter()
        .find(|message| message.role == Role::User)
        .expect("the request carries the user message");
    assert_eq!(user.text(), "May the agent push?");
    assert!(
        user.created_at >= before && user.created_at <= after,
        "{} is outside [{before}, {after}]",
        user.created_at
    );
}

/// The dialogue reports its operations to the runner's diagnostics, under
/// the runtime's provider type and model and with fresh operation ids.
#[tokio::test]
async fn the_approval_dialogue_reports_its_operations_to_the_runner_diagnostics() {
    let provider = answering("Deny the push.");
    let diagnostics = Arc::new(RecordingDiagnostics::default());
    let runner = runner_with_diagnostics(&provider, &diagnostics);
    runner
        .approval_dialogue(
            "May the agent push?",
            Vec::new(),
            &review_runtime(),
            "You decide approval requests.".into(),
            &[],
            &CancellationToken::new(),
        )
        .await
        .expect("an answered dialogue succeeds");

    let started = diagnostics.started();
    assert!(
        started.iter().any(|start| start.kind == "Provider"),
        "{started:?}"
    );
    for start in &started {
        assert_eq!(start.provider, "openai-compatible", "{start:?}");
        assert_eq!(start.model, "review-model", "{start:?}");
        assert!(is_fresh_operation_id(&start.operation_id), "{start:?}");
    }
}
