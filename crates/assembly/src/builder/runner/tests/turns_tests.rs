//! Turn execution of a scripted runner: follow-ups, the lost-guidance record,
//! the authorization run, the next input's id and provenance, the options of
//! `Runner::scripted_with_clock`, manual compaction and one-shot text.

use super::*;
use otto_agent::oneshot::{TextRequest, TextResponse};
use otto_core::model::{InputProvenance, InputSource, Role};
use otto_turn_limits::budget::BudgetPolicy;

/// Answers only once the turn is cancelled, so the test decides when guidance
/// is still waiting for a safe boundary.
struct CancelledProvider;

#[async_trait::async_trait]
impl Provider for CancelledProvider {
    async fn complete(
        &self,
        _request: &Request,
        _emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        control.cancellation_token().cancelled().await;
        ProviderSettlement::failed(
            ProviderError::Cancelled,
            1,
            otto_core::model::EffectCertainty::Unknown,
        )
    }
}

/// A compaction summary with every heading the structure check requires and
/// `note` under each.
fn structured_summary(note: &str) -> String {
    [
        "## Goal",
        "## Constraints & Preferences",
        "## Observations",
        "## Progress",
        "### Done",
        "### In Progress",
        "### Blocked",
        "## Key Decisions",
        "## Next Steps",
        "## Critical Context",
    ]
    .iter()
    .map(|heading| format!("{heading}\n{note}\n"))
    .collect::<Vec<_>>()
    .join("\n")
}

#[tokio::test]
async fn a_follow_up_is_recorded_as_agent_context_and_answered() {
    let provider = answering("noted");
    let runner = scripted(&provider);
    let mut sink = |_| {};
    runner
        .run_followup_with_system_context(
            "check the build",
            "",
            BudgetScope::Fresh(BudgetPolicy::default()),
            &mut sink,
            &CancellationToken::new(),
        )
        .await
        .expect("an answered follow-up succeeds");

    let messages = runner.session().messages();
    let followup = messages
        .iter()
        .find(|message| message.context_type == "agent_followup")
        .expect("the follow-up is persisted");
    assert_eq!(followup.role, Role::Context);
    assert!(followup.display);
    assert_eq!(followup.text(), "[Agent follow-up]\ncheck the build");
    assert_eq!(
        followup.input_provenance,
        Some(InputProvenance::local(InputSource::Agent))
    );
    assert_eq!(texts(&runner, Role::Assistant), vec!["noted"]);
    assert_eq!(provider.requests().len(), 1);
}

#[tokio::test]
async fn a_cancelled_follow_up_returns_its_error() {
    let provider = answering("never sent");
    let runner = scripted(&provider);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let mut sink = |_| {};
    let result = runner
        .run_followup_with_system_context(
            "check the build",
            "",
            BudgetScope::Fresh(BudgetPolicy::default()),
            &mut sink,
            &cancel,
        )
        .await;

    assert!(
        matches!(result, Err(AgentError::Provider(ProviderError::Cancelled))),
        "{result:?}"
    );
    assert!(provider.requests().is_empty());
}

/// The persisted notice of lost guidance carries the time it was written,
/// not the default timestamp of `Message`.
#[tokio::test]
async fn the_lost_guidance_notice_is_stamped_with_the_time_it_was_written() {
    let runner = Runner::scripted(
        SharedSession::memory(Header::default()),
        Arc::new(CancelledProvider),
        Arc::new(Tasks::new()),
    );
    let steering = runner.steering();
    let cancel = CancellationToken::new();
    let before = Utc::now();
    let interrupt = async {
        while steering.ticket().is_none() {
            tokio::task::yield_now().await;
        }
        steering.submit("keep my exact words").expect("active run");
        cancel.cancel();
    };
    let mut sink = |_| {};
    let (result, ()) = tokio::join!(runner.run("hello", &mut sink, &cancel), interrupt);
    let after = Utc::now();

    assert!(result.is_err(), "a cancelled turn reports its error");
    let notice = runner
        .session()
        .messages()
        .into_iter()
        .find(|message| message.context_type == "agent_steering")
        .expect("persisted steering-loss notice");
    assert!(
        notice.created_at >= before && notice.created_at <= after,
        "{} is outside [{before}, {after}]",
        notice.created_at
    );
}

/// A run scopes approval authorization to the active task; a scheduled
/// label set before the run is kept.
#[tokio::test]
async fn a_run_scopes_authorization_to_the_active_task_unless_a_schedule_set_it() {
    let provider = answering("done");
    let runner = scripted(&provider);
    let _task = Arc::clone(&runner.task_control)
        .begin("session-1", "inspect the repository")
        .expect("no task is active yet");
    let scope = runner
        .task_control
        .authorization_scope()
        .expect("an active task has a scope");
    let cancel = CancellationToken::new();
    let mut sink = |_| {};

    runner.run("first", &mut sink, &cancel).await.expect("turn");
    assert_eq!(*runner.authorization_run.lock().unwrap(), scope);

    runner.set_scheduled_authorization_run("nightly-report");
    runner
        .run("second", &mut sink, &cancel)
        .await
        .expect("turn");
    assert_eq!(
        *runner.authorization_run.lock().unwrap(),
        "schedule:nightly-report"
    );
}

/// Without an active task each run gets a fresh input id as its
/// authorization scope.
#[tokio::test]
async fn a_run_without_an_active_task_uses_a_fresh_input_id_as_its_scope() {
    let provider = answering("done");
    let runner = scripted(&provider);
    let mut sink = |_| {};
    runner
        .run("first", &mut sink, &CancellationToken::new())
        .await
        .expect("turn");

    let scope = runner.authorization_run.lock().unwrap().clone();
    let random = scope.strip_prefix("in_").unwrap_or_default();
    assert_eq!(random.len(), 32, "{scope:?}");
    assert!(
        random.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{scope:?}"
    );
}

#[tokio::test]
async fn the_next_input_id_and_provenance_are_recorded_on_the_user_message() {
    let provider = answering("done");
    let runner = scripted(&provider);
    runner.set_next_input_id(Some("client-request-7".into()));
    runner.set_next_input_provenance(Some(InputProvenance::local(InputSource::Tui)));
    let mut sink = |_| {};
    runner
        .run("hello", &mut sink, &CancellationToken::new())
        .await
        .expect("turn");

    let messages = runner.session().messages();
    let user = messages
        .iter()
        .find(|message| message.role == Role::User)
        .expect("user message");
    assert_eq!(user.input_id, "client-request-7");
    assert_eq!(
        user.input_provenance,
        Some(InputProvenance::local(InputSource::Tui))
    );
}

/// `Runner::scripted_with_clock` sends model `test-model` as provider
/// `openai-compatible` and stamps messages with the current time.
#[tokio::test]
async fn a_scripted_runner_uses_its_fixed_model_provider_name_and_clock() {
    let provider = answering("done");
    let runner = scripted(&provider);
    let before = Utc::now();
    let mut events = Vec::new();
    let mut sink = |event| events.push(event);
    runner
        .run("hello", &mut sink, &CancellationToken::new())
        .await
        .expect("turn");
    let after = Utc::now();

    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].model, "test-model");
    let calls: Vec<(String, String)> = events
        .iter()
        .filter_map(|event| match event {
            Event::ProviderApiCall {
                provider, model, ..
            } => Some((provider.clone(), model.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        calls,
        vec![("openai-compatible".to_string(), "test-model".to_string())]
    );
    for message in runner.session().messages() {
        assert!(
            message.created_at >= before && message.created_at <= after,
            "{:?} at {} is outside [{before}, {after}]",
            message.role,
            message.created_at
        );
    }
}

/// A manual compaction of a scripted runner sizes its summary request with
/// the scripted sizer and writes a checkpoint.
#[tokio::test]
async fn a_manual_compaction_of_a_scripted_runner_writes_a_checkpoint() {
    let provider = FakeProvider::new();
    provider.add_route(
        match_any,
        vec![
            assistant_text("first answer", Usage::default()),
            assistant_text("second answer", Usage::default()),
            assistant_text(&structured_summary("the summary"), Usage::default()),
        ],
    );
    let runner = scripted(&provider);
    let cancel = CancellationToken::new();
    let mut sink = |_| {};
    runner
        .run("first question", &mut sink, &cancel)
        .await
        .expect("turn");
    runner
        .run("second question", &mut sink, &cancel)
        .await
        .expect("turn");

    let result = runner
        .compact("", &mut sink, &cancel)
        .await
        .expect("compaction succeeds");
    assert!(!result.noop);
    assert!(!result.automatic);
    assert_eq!(result.reason, otto_agent::CompactionReason::Manual);
    let checkpoint = runner
        .session()
        .latest_compaction()
        .expect("a checkpoint is written");
    assert!(!result.checkpoint_id.is_empty());
    assert_eq!(result.checkpoint_id, checkpoint.id);
    assert!(
        checkpoint.summary.contains("the summary"),
        "{}",
        checkpoint.summary
    );
    assert_eq!(provider.requests().len(), 3);
}

#[tokio::test]
async fn complete_text_returns_the_provider_answer_and_its_usage() {
    let usage = Usage {
        input_tokens: 7,
        output_tokens: 3,
        ..Usage::default()
    };
    let provider = FakeProvider::new();
    provider.add_route(match_any, vec![assistant_text("plain answer", usage)]);
    let runner = scripted(&provider);
    let response = runner
        .complete_text(
            &TextRequest {
                system_prompt: "Answer briefly.",
                user_text: "what is two plus two",
                maximum_bytes: 100,
            },
            "advice",
            &CancellationToken::new(),
        )
        .await
        .expect("an answered request succeeds");

    assert_eq!(
        response,
        TextResponse {
            text: "plain answer".into(),
            usage,
            usage_present: true,
            cached_input_tokens_present: true,
        }
    );
    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].system_prompt, "Answer briefly.");
    assert!(runner.session().messages().is_empty());
}
