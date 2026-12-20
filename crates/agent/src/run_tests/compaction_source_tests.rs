//! Compaction tests: the summary call's operation control, provider stop
//! errors, remote compaction results, and the session revision and citation
//! sources a local compaction reads.

use std::collections::BTreeMap;
use std::time::Duration;

use super::compaction_result_tests::{completed, planned, started, uncompacted_estimate};
use super::*;
use crate::{CompactionMode, CompactionPlan, CompactionReason, CompactionResult};
use otto_core::model::OperationStopReason;
use otto_transcript::recall::{CitationSources, SourceRef};

/// What a provider call observed on the control it was given.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Observed {
    cancelled: bool,
    remaining: Option<Duration>,
    stop_reason: Option<OperationStopReason>,
}

/// Emits scripted stream events, then records what the control reports and
/// returns one scripted response.
struct ControlProbeProvider {
    events: Vec<StreamEvent>,
    response: Mutex<Option<Response>>,
    remote_compaction: bool,
    observed: Mutex<Vec<Observed>>,
}

impl ControlProbeProvider {
    fn new(events: Vec<StreamEvent>, turn: Turn, remote_compaction: bool) -> Self {
        Self {
            events,
            response: Mutex::new(Some(turn.outcome.expect("a scripted response"))),
            remote_compaction,
            observed: Mutex::new(Vec::new()),
        }
    }

    fn observed(&self) -> Vec<Observed> {
        self.observed.lock().expect("observed").clone()
    }
}

#[async_trait::async_trait]
impl Provider for ControlProbeProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            remote_compaction: if self.remote_compaction {
                RemoteCompactionSupport::ResponsesV2
            } else {
                RemoteCompactionSupport::Unsupported
            },
        }
    }

    async fn complete(
        &self,
        _request: &Request,
        emit: StreamSink<'_>,
        control: &dyn OperationControl,
    ) -> ProviderSettlement {
        for event in self.events.clone() {
            emit(event);
        }
        self.observed.lock().expect("observed").push(Observed {
            cancelled: control.cancellation_token().is_cancelled(),
            remaining: control.remaining(),
            stop_reason: control.stop_reason(),
        });
        let response = self
            .response
            .lock()
            .expect("response")
            .take()
            .expect("one call");
        ProviderSettlement::succeeded(response, 1)
    }
}

/// A control with a 42 s deadline whose stop reason is set while admission
/// still passes, so the agent's own stop checks let the provider call run.
struct DeadlineControl {
    token: CancellationToken,
}

impl OperationControl for DeadlineControl {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.token
    }

    fn remaining(&self) -> Option<Duration> {
        Some(Duration::from_secs(42))
    }

    fn stop_reason(&self) -> Option<OperationStopReason> {
        Some(OperationStopReason::Shutdown)
    }

    fn admission_stop_reason(&self) -> Option<OperationStopReason> {
        None
    }
}

#[tokio::test]
async fn a_summary_stream_past_its_bound_cancels_only_the_summary_call() {
    let agent = Agent::new(
        ControlProbeProvider::new(
            vec![StreamEvent::TextDelta {
                text: "x".repeat(200_000),
            }],
            Turn::summary(&structured_summary()),
            false,
        ),
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let cancel = CancellationToken::new();
    let error = agent
        .compact("", &mut |_| {}, &cancel)
        .await
        .expect_err("the stream is rejected");

    assert_eq!(
        error.to_string(),
        "invalid compaction summary: streamed response exceeded its bound or attempted a tool call"
    );
    assert_eq!(
        agent.provider().observed(),
        [Observed {
            cancelled: true,
            remaining: None,
            stop_reason: None,
        }]
    );
    assert!(!cancel.is_cancelled());
}

#[tokio::test]
async fn visible_remote_compaction_output_cancels_only_the_remote_call() {
    let agent = Agent::new(
        ControlProbeProvider::new(
            vec![StreamEvent::TextDelta {
                text: "visible".into(),
            }],
            Turn::remote_compaction("compact-1", "opaque"),
            true,
        ),
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let cancel = CancellationToken::new();
    let error = agent
        .compact("", &mut |_| {}, &cancel)
        .await
        .expect_err("visible output is rejected");

    assert_eq!(
        error.to_string(),
        "remote compaction returned visible output: responses remote compaction protocol error"
    );
    assert!(agent.provider().observed()[0].cancelled);
    assert!(!cancel.is_cancelled());
}

#[tokio::test]
async fn the_summary_call_sees_the_callers_deadline_and_stop_reason() {
    let agent = Agent::new(
        ControlProbeProvider::new(Vec::new(), Turn::summary(&structured_summary()), false),
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let control = DeadlineControl {
        token: CancellationToken::new(),
    };
    let _ = agent.compact_with_control("", &mut |_| {}, &control).await;

    assert_eq!(
        agent.provider().observed(),
        [Observed {
            cancelled: false,
            remaining: Some(Duration::from_secs(42)),
            stop_reason: Some(OperationStopReason::Shutdown),
        }]
    );
}

async fn summary_failure(error: ProviderError) -> AgentError {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn {
            events: Vec::new(),
            outcome: Err(error),
        }]),
        EchoExecutor::default(),
        seeded_session().await,
        options(),
    );
    let error = agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect_err("the summary call failed");
    assert!(agent.session().latest_compaction().is_none());
    error
}

#[tokio::test]
async fn a_cancelled_or_expired_summary_call_keeps_its_provider_error() {
    assert!(matches!(
        summary_failure(ProviderError::Cancelled).await,
        AgentError::Provider(ProviderError::Cancelled)
    ));
    assert!(matches!(
        summary_failure(ProviderError::DeadlineExceeded).await,
        AgentError::Provider(ProviderError::DeadlineExceeded)
    ));
    assert_eq!(
        summary_failure(ProviderError::Other("unavailable".into()))
            .await
            .to_string(),
        "compaction summary provider request failed: unavailable"
    );
}

// -- remote compaction -----------------------------------------------------

async fn compact_remote_proactively(
    turn: Turn,
    session: MemorySession,
) -> (
    Agent<FakeProvider, EchoExecutor, MemorySession>,
    CompactionResult,
    Vec<Event>,
) {
    let agent = Agent::new(
        FakeProvider::new(vec![turn]).with_remote_compaction(),
        EchoExecutor::default(),
        session,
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
        .expect("remote compaction");
    (agent, result, events)
}

#[tokio::test]
async fn a_proactive_remote_compaction_reports_its_exact_result() {
    let session = seeded_session().await;
    let before = session.model_messages();
    let (_, result, events) =
        compact_remote_proactively(Turn::remote_compaction("compact-1", "opaque"), session).await;

    assert_eq!(
        started(&events),
        [CompactionResult {
            reason: CompactionReason::Threshold,
            automatic: true,
            ..CompactionResult::default()
        }]
    );
    assert_eq!(
        planned(&events),
        [CompactionPlan {
            reason: CompactionReason::Threshold,
            automatic: true,
            tokens_before: Some(uncompacted_estimate(&before)),
            estimated_tokens_after: None,
            summarized_messages: 6,
            retained_messages: 0,
            mode: CompactionMode::Remote,
        }]
    );
    // The provider-reported input tokens replace the local estimate.
    let expected = CompactionResult {
        checkpoint_id: "compact-1".into(),
        reason: CompactionReason::Threshold,
        tokens_before: Some(50),
        estimated_tokens_after: None,
        automatic: true,
        usage: Usage {
            input_tokens: 50,
            output_tokens: 2,
            cached_input_tokens: 20,
            ..Usage::default()
        },
        usage_present: true,
        cached_input_tokens_present: true,
        noop: false,
    };
    assert_eq!(result, expected);
    assert_eq!(completed(&events), [expected]);
}

#[tokio::test]
async fn a_remote_compaction_without_usage_keeps_the_local_estimate() {
    let session = seeded_session().await;
    let before = session.model_messages();
    let mut turn = Turn::remote_compaction("compact-1", "opaque");
    if let Ok(response) = &mut turn.outcome {
        response.message.usage = None;
        response.cached_input_tokens_present = true;
    }
    let (_, result, _) = compact_remote_proactively(turn, session).await;

    assert_eq!(
        result,
        CompactionResult {
            checkpoint_id: "compact-1".into(),
            reason: CompactionReason::Threshold,
            tokens_before: Some(uncompacted_estimate(&before)),
            estimated_tokens_after: None,
            automatic: true,
            usage: Usage::default(),
            usage_present: false,
            cached_input_tokens_present: false,
            noop: false,
        }
    );
}

#[tokio::test]
async fn a_remote_compaction_retry_is_reported_and_does_not_fail_the_call() {
    let turn =
        Turn::remote_compaction("compact-1", "opaque").with_events(vec![StreamEvent::Retry {
            attempt: 2,
            max_attempts: 4,
            delay: Duration::from_secs(1),
            reason: "connection interrupted".into(),
            interrupted_output: false,
        }]);
    let (agent, result, events) = compact_remote_proactively(turn, seeded_session().await).await;

    assert_eq!(result.checkpoint_id, "compact-1");
    assert!(agent.session().remote_compaction().is_some());
    let api_call = events
        .iter()
        .find_map(|event| match event {
            Event::ProviderApiCall { operation_id, .. } => Some(operation_id.clone()),
            _ => None,
        })
        .expect("a provider call event");
    let retries: Vec<_> = events
        .iter()
        .filter(|event| matches!(event, Event::ProviderRetry { .. }))
        .cloned()
        .collect();
    assert_eq!(
        retries,
        [Event::ProviderRetry {
            operation_id: api_call,
            attempt: 2,
            max_attempts: 4,
            delay: Duration::from_secs(1),
            reason: "connection interrupted".into(),
            interrupted_output: false,
        }]
    );
}

async fn session_with_remote_checkpoint(provider: &str) -> MemorySession {
    let session = seeded_session().await;
    session
        .append_remote_compaction(RemoteCompaction {
            provider: provider.into(),
            id: format!("{provider}-1"),
            encrypted_content: "opaque".into(),
        })
        .await
        .expect("remote checkpoint");
    for (id, role, text) in [("u3", Role::User, "q"), ("a3", Role::Assistant, "a")] {
        session
            .append(super::compaction_result_tests::message(id, role, text))
            .await
            .expect("append");
    }
    session
}

fn ids(messages: &[Message]) -> Vec<String> {
    messages.iter().map(|message| message.id.clone()).collect()
}

#[tokio::test]
async fn a_remote_checkpoint_of_another_provider_is_not_reused() {
    let session = session_with_remote_checkpoint("other").await;
    let all = ids(&session.model_messages());
    let (agent, _, _) =
        compact_remote_proactively(Turn::remote_compaction("compact-2", "opaque-2"), session).await;

    let request = &agent.provider().requests()[0];
    assert!(request.request_remote_compaction);
    assert_eq!(request.remote_compaction, None);
    assert_eq!(ids(&request.messages), all);
}

#[tokio::test]
async fn a_remote_checkpoint_of_the_same_provider_is_sent_with_only_its_tail() {
    let session = session_with_remote_checkpoint("fake").await;
    let checkpoint = session.remote_compaction();
    let (agent, _, _) =
        compact_remote_proactively(Turn::remote_compaction("compact-2", "opaque-2"), session).await;

    let request = &agent.provider().requests()[0];
    assert_eq!(request.remote_compaction, checkpoint);
    assert_eq!(ids(&request.messages), ["u3", "a3"]);
}

// -- session revision and citation sources ---------------------------------

/// A `MemorySession` that reports a local compaction revision and citation
/// sources, and records the revision each local checkpoint was appended at.
struct RevisionSession {
    inner: MemorySession,
    revision: Mutex<String>,
    /// The revision the session moves to when citation sources are read, to
    /// model a concurrent append during preparation.
    revision_after_sources: Option<String>,
    sources: Option<(String, BTreeMap<String, SourceRef>)>,
    appended_at: Mutex<Vec<Option<String>>>,
}

impl RevisionSession {
    async fn new(sources: Option<(&str, BTreeMap<String, SourceRef>)>) -> Self {
        Self {
            inner: seeded_session().await,
            revision: Mutex::new("r1".into()),
            revision_after_sources: None,
            sources: sources.map(|(revision, fresh)| (revision.to_owned(), fresh)),
            appended_at: Mutex::new(Vec::new()),
        }
    }

    fn appended_at(&self) -> Vec<Option<String>> {
        self.appended_at.lock().expect("appended").clone()
    }
}

#[async_trait::async_trait]
impl Session for RevisionSession {
    fn messages(&self) -> Vec<Message> {
        self.inner.messages()
    }
    async fn append(&self, message: Message) -> Result<(), otto_core::session_error::SessionError> {
        self.inner.append(message).await
    }
    fn latest_compaction(&self) -> Option<otto_transcript::CompactionMetadata> {
        self.inner.latest_compaction()
    }
    async fn append_compaction(
        &self,
        checkpoint: otto_transcript::CompactionCheckpoint,
    ) -> Result<otto_transcript::CompactionMetadata, otto_core::session_error::SessionError> {
        self.inner.append_compaction(checkpoint).await
    }
    fn local_compaction_revision(&self) -> Option<String> {
        Some(self.revision.lock().expect("revision").clone())
    }
    fn citation_sources(
        &self,
        _ids: &[String],
        _inherited: &[SourceRef],
        _redactor: &dyn otto_core::redaction::RecallRedaction,
    ) -> Option<CitationSources> {
        if let Some(next) = &self.revision_after_sources {
            *self.revision.lock().expect("revision") = next.clone();
        }
        self.sources
            .as_ref()
            .map(|(revision, fresh)| CitationSources {
                revision: revision.clone(),
                fresh: fresh.clone(),
                inherited: Default::default(),
            })
    }
    async fn append_local_compaction(
        &self,
        checkpoint: otto_transcript::CompactionCheckpoint,
        revision: Option<&str>,
    ) -> Result<otto_transcript::CompactionMetadata, otto_core::session_error::SessionError> {
        self.appended_at
            .lock()
            .expect("appended")
            .push(revision.map(str::to_owned));
        self.inner.append_compaction(checkpoint).await
    }
    async fn append_operation_fact(
        &self,
        fact: otto_transcript::OperationFact,
    ) -> Result<(), otto_core::session_error::SessionError> {
        self.inner.append_operation_fact(fact).await
    }
    fn operation_ledger(&self) -> otto_transcript::OperationLedger {
        self.inner.operation_ledger()
    }
    async fn append_custom(
        &self,
        custom_type: &str,
        data: &str,
    ) -> Result<(), otto_core::session_error::SessionError> {
        self.inner.append_custom(custom_type, data).await
    }
    fn observed_capabilities(&self) -> Option<otto_transcript::Capabilities> {
        self.inner.observed_capabilities()
    }
    fn interrupted_turn(&self) -> Option<otto_transcript::InterruptedTurn> {
        self.inner.interrupted_turn()
    }
    fn plan(&self) -> Vec<otto_transcript::PlanStep> {
        self.inner.plan()
    }
    fn memory_references(&self) -> Vec<otto_transcript::TurnMemoryReferences> {
        self.inner.memory_references()
    }
    async fn append_input_if_absent(
        &self,
        input_id: &str,
        message: Message,
    ) -> Result<otto_transcript::AppendOutcome, otto_core::session_error::SessionError> {
        self.inner.append_input_if_absent(input_id, message).await
    }
    fn has_input(&self, input_id: &str) -> bool {
        self.inner.has_input(input_id)
    }
}

fn source_ref(entry: &str) -> SourceRef {
    SourceRef::for_entry("session-a", entry)
}

/// Fresh citation sources for the oldest summarized message.
fn fresh_sources() -> BTreeMap<String, SourceRef> {
    BTreeMap::from([("u0".to_owned(), source_ref("u0"))])
}

fn revision_agent(session: RevisionSession) -> Agent<FakeProvider, EchoExecutor, RevisionSession> {
    Agent::new(
        FakeProvider::new(vec![Turn::summary(&structured_summary())]),
        EchoExecutor::default(),
        session,
        options(),
    )
}

async fn assert_source_changed(session: RevisionSession) {
    let agent = revision_agent(session);
    let error = agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect_err("a changed source stops the compaction");
    assert_eq!(
        error.to_string(),
        "local compaction source changed: retry on the new active context"
    );
    assert!(agent.provider().requests().is_empty());
    assert!(agent.session().appended_at().is_empty());
}

#[tokio::test]
async fn a_revision_change_during_preparation_stops_the_compaction() {
    let mut session = RevisionSession::new(None).await;
    session.revision_after_sources = Some("r2".into());
    assert_source_changed(session).await;
}

#[tokio::test]
async fn citation_sources_of_another_revision_stop_the_compaction() {
    assert_source_changed(RevisionSession::new(Some(("r0", fresh_sources()))).await).await;
}

#[tokio::test]
async fn sources_without_fresh_messages_send_an_uncited_request_at_the_read_revision() {
    let agent = revision_agent(RevisionSession::new(Some(("r1", BTreeMap::new()))).await);
    agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("compact");

    let request = &agent.provider().summary_requests()[0];
    assert_eq!(request.system_prompt, SUMMARIZATION_SYSTEM_PROMPT);
    assert!(!request.messages[0].text().contains("[source-ref]"));
    assert_eq!(agent.session().appended_at(), [Some("r1".to_owned())]);
}

#[tokio::test]
async fn fresh_sources_label_the_summarized_messages() {
    let agent = revision_agent(RevisionSession::new(Some(("r1", fresh_sources()))).await);
    agent
        .compact("", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("compact");

    let request = &agent.provider().summary_requests()[0];
    assert!(
        request
            .system_prompt
            .starts_with(SUMMARIZATION_SYSTEM_PROMPT)
            && request.system_prompt.contains("OTTO_SOURCE_CLAIMS"),
        "{}",
        request.system_prompt
    );
    let label = format!(
        "[source-ref] {}",
        serde_json::to_string(&source_ref("u0")).expect("encode")
    );
    let input = request.messages[0].text();
    assert_eq!(input.matches("[source-ref]").count(), 1, "{input}");
    assert!(input.contains(&label), "{input}");
    assert_eq!(agent.session().appended_at(), [Some("r1".to_owned())]);
}

/// Runs an overflow compaction, which always sends a standalone summary
/// request, and returns that request.
async fn overflow_summary_request(
    fresh: BTreeMap<String, SourceRef>,
    hard_input_window: i64,
) -> Result<Request, AgentError> {
    let agent = Agent::new(
        FakeProvider::new(vec![Turn::summary(&structured_summary())]),
        EchoExecutor::default(),
        RevisionSession::new(Some(("r1", fresh))).await,
        Options {
            compaction: CompactionSettings {
                hard_input_window,
                ..CompactionSettings::default()
            },
            ..options()
        },
    );
    let state = crate::overflow::RunDispatchState::default();
    agent
        .compact_locked(
            crate::compaction::Trigger::Overflow(&state),
            &mut |_| {},
            &CancellationToken::new(),
        )
        .await?;
    let requests = agent.provider().summary_requests();
    assert_eq!(requests.len(), 1);
    Ok(requests[0].clone())
}

#[tokio::test]
async fn a_cited_request_over_the_budget_falls_back_to_an_uncited_request() {
    let uncited = overflow_summary_request(BTreeMap::new(), 1_000_000)
        .await
        .expect("uncited compaction");
    // The window fits the uncited request exactly; the citation instructions
    // and the source label push the cited request over it.
    let window = otto_context_estimate::estimate_unanchored_request(&uncited);
    let sent = overflow_summary_request(fresh_sources(), window)
        .await
        .expect("the uncited fallback fits");

    assert_eq!(sent.system_prompt, SUMMARIZATION_SYSTEM_PROMPT);
    assert_eq!(sent.messages, uncited.messages);
}
