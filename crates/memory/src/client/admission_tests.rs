//! Unit tests for admission stop handling, guard chunking, forget capability
//! checks, close admission, error sanitizing, observation input classes and
//! guard field extraction in `Client`.

use super::*;
use crate::{MAX_GUARD_BYTES, MAX_GUARD_FIELDS};
use otto_core::memory::ErrorDiagnostic;
use otto_core::model::OperationStopReason;
use std::sync::{Mutex, atomic::AtomicUsize};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Operation control with independently chosen stop reason, cancellation and
/// remaining budget.
struct Control {
    token: CancellationToken,
    remaining: Option<Duration>,
    stop: Option<OperationStopReason>,
}

impl Control {
    fn new(
        stop: Option<OperationStopReason>,
        cancelled: bool,
        remaining: Option<Duration>,
    ) -> Self {
        let token = CancellationToken::new();
        if cancelled {
            token.cancel();
        }
        Self {
            token,
            remaining,
            stop,
        }
    }
}

impl OperationControl for Control {
    fn cancellation_token(&self) -> &CancellationToken {
        &self.token
    }
    fn remaining(&self) -> Option<Duration> {
        self.remaining
    }
    fn stop_reason(&self) -> Option<OperationStopReason> {
        self.stop
    }
}

/// Service with recall, forget and close. `recall_error` replaces the recall
/// result with that error.
struct Service {
    description: ServiceDescription,
    calls: AtomicUsize,
    close_calls: AtomicUsize,
    recall_error: Option<Error>,
}

impl Service {
    fn new(forget_targets: Vec<ForgetTargetKind>, forget_levels: Vec<ForgetLevel>) -> Self {
        let mut forget = Capability::new(Operation::Forget);
        forget.supports_delegated_learning = true;
        forget.effects = vec![Effect::ChangeMemory];
        forget.forget_targets = forget_targets;
        forget.forget_levels = forget_levels;
        let mut observe = Capability::new(Operation::Observe);
        observe.supports_delegated_learning = true;
        Self {
            description: ServiceDescription {
                identity: "fake-service".into(),
                encryption_at_rest: None,
                version: 1,
                capabilities: vec![Capability::new(Operation::Recall), forget, observe],
            },
            calls: AtomicUsize::new(0),
            close_calls: AtomicUsize::new(0),
            recall_error: None,
        }
    }
    fn receipt(request_id: &str, coverage: Option<ForgetCoverage>) -> Receipt {
        Receipt {
            request_id: request_id.into(),
            admission: Admission::Acknowledged,
            completion: Completion::Complete,
            visibility: Visibility::Unknown,
            items: vec![],
            forget_coverage: coverage,
        }
    }
}

#[async_trait::async_trait]
impl MemoryService for Service {
    fn describe(&self) -> ServiceDescription {
        self.description.clone()
    }
    async fn recall(&self, _: &RecallRequest, _: &dyn OperationControl) -> Result<RecallResult> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = &self.recall_error {
            return Err(error.clone());
        }
        Ok(RecallResult {
            items: vec![],
            used_tokens: Some(0),
            coverage: Coverage::Unknown,
        })
    }
    async fn observe(&self, request: &ObserveRequest, _: &dyn OperationControl) -> Result<Receipt> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Self::receipt(&request.request_id, None))
    }
    async fn forget(&self, request: &ForgetRequest, _: &dyn OperationControl) -> Result<Receipt> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Self::receipt(
            &request.request_id,
            Some(ForgetCoverage {
                achieved: vec![request.coverage],
                remaining: vec![],
            }),
        ))
    }
    async fn close(&self, _: &dyn OperationControl) -> Result<()> {
        self.close_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// Guard that admits every input and records the fields of each call as
/// `(name, value)` pairs, one vector per call.
#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<Vec<(String, String)>>>,
}

impl ContentGuard for Recorder {
    fn check(&self, input: &GuardInput) -> crate::Result<()> {
        self.calls.lock().unwrap().push(
            input
                .fields
                .iter()
                .map(|field| (field.name.clone(), field.value.clone()))
                .collect(),
        );
        Ok(())
    }
}

fn user_scope() -> Scope {
    Scope {
        namespace: "user".into(),
        id: "u1".into(),
    }
}

fn context() -> MemoryContext {
    MemoryContext {
        principal: "human".into(),
        scopes: vec![user_scope()],
        write_scope: Some(user_scope()),
        workspace_id: None,
        session_id: None,
        task_id: None,
        origin: Origin::Human,
    }
}

fn grant(classes: &[&str]) -> LearningGrant {
    LearningGrant {
        scopes: vec![user_scope()],
        input_classes: classes.iter().map(|class| class.to_string()).collect(),
        background: false,
    }
}

fn recall_request() -> RecallRequest {
    RecallRequest {
        scope_filter: None,
        context: context(),
        query: "tabs".into(),
        limit: 10,
        token_budget: 1000,
    }
}

fn forget_request(target: ForgetTarget, coverage: ForgetLevel) -> ForgetRequest {
    ForgetRequest {
        context: context(),
        request_id: "f1".into(),
        target,
        coverage,
    }
}

fn new_client(service: Service) -> (Arc<Service>, Client) {
    let service = Arc::new(service);
    let client = Client::new(service.clone(), grant(&["explicit_memory"])).unwrap();
    (service, client)
}

fn canceled(diagnostic: ErrorDiagnostic) -> Error {
    Error {
        diagnostic: Some(diagnostic),
        ..Error::new(ErrorKind::Canceled)
    }
}

#[tokio::test]
async fn admission_stops_with_timeout_or_cancelled_diagnostic_before_the_service() {
    let zero = Some(Duration::ZERO);
    let ten = Some(Duration::from_secs(10));
    // (stop reason, token cancelled, remaining budget, expected diagnostic)
    let cases = [
        (
            Some(OperationStopReason::Deadline),
            false,
            None,
            ErrorDiagnostic::Timeout,
        ),
        (
            Some(OperationStopReason::Deadline),
            true,
            ten,
            ErrorDiagnostic::Timeout,
        ),
        (
            Some(OperationStopReason::UserCancellation),
            false,
            None,
            ErrorDiagnostic::Cancelled,
        ),
        (
            Some(OperationStopReason::Shutdown),
            false,
            ten,
            ErrorDiagnostic::Cancelled,
        ),
        // A zero remaining budget is a deadline when nothing else stopped the operation.
        (None, false, zero, ErrorDiagnostic::Timeout),
        // An explicit cancellation wins over a zero budget and over no budget.
        (None, true, zero, ErrorDiagnostic::Cancelled),
        (None, true, None, ErrorDiagnostic::Cancelled),
        (None, true, ten, ErrorDiagnostic::Cancelled),
    ];
    for (stop, cancelled, remaining, diagnostic) in cases {
        let (service, client) = new_client(Service::new(
            vec![ForgetTargetKind::Scope],
            vec![ForgetLevel::Suppress],
        ));
        let control = Control::new(stop, cancelled, remaining);
        let error = client
            .recall(&recall_request(), &control)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            canceled(diagnostic),
            "stop {stop:?}, cancelled {cancelled}, remaining {remaining:?}"
        );
        assert_eq!(service.calls.load(Ordering::SeqCst), 0);
    }
    // A running operation with budget left is admitted.
    let (service, client) = new_client(Service::new(
        vec![ForgetTargetKind::Scope],
        vec![ForgetLevel::Suppress],
    ));
    client
        .recall(&recall_request(), &Control::new(None, false, ten))
        .await
        .unwrap();
    assert_eq!(service.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn close_with_a_stopped_control_returns_canceled_without_closing_the_service() {
    let zero = Some(Duration::ZERO);
    for (stop, cancelled, remaining) in [
        (Some(OperationStopReason::UserCancellation), false, None),
        (
            Some(OperationStopReason::Deadline),
            false,
            Some(Duration::from_secs(10)),
        ),
        (None, true, None),
        (None, false, zero),
    ] {
        let (service, client) = new_client(Service::new(
            vec![ForgetTargetKind::Scope],
            vec![ForgetLevel::Suppress],
        ));
        let error = client
            .close(&Control::new(stop, cancelled, remaining))
            .await
            .unwrap_err();
        assert_eq!(error, Error::new(ErrorKind::Canceled));
        assert_eq!(service.close_calls.load(Ordering::SeqCst), 0);
        assert!(client.is_closed());
    }
    let (service, client) = new_client(Service::new(
        vec![ForgetTargetKind::Scope],
        vec![ForgetLevel::Suppress],
    ));
    client
        .close(&Control::new(None, false, Some(Duration::from_secs(10))))
        .await
        .unwrap();
    assert_eq!(service.close_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn service_error_keeps_kind_and_diagnostic_and_drops_the_service_detail() {
    for diagnostic in [
        None,
        Some(ErrorDiagnostic::Timeout),
        Some(ErrorDiagnostic::Cancelled),
    ] {
        let mut raw = Service::new(vec![ForgetTargetKind::Scope], vec![ForgetLevel::Suppress]);
        raw.recall_error = Some(Error {
            kind: ErrorKind::Unavailable,
            detail: "service-supplied detail",
            diagnostic,
        });
        let (_, client) = new_client(raw);
        let error = client
            .recall(&recall_request(), &CancellationToken::new())
            .await
            .unwrap_err();
        assert_eq!(
            error,
            Error {
                kind: ErrorKind::Unavailable,
                detail: "memory service unavailable",
                diagnostic,
            }
        );
    }
}

#[tokio::test]
async fn forget_requires_both_the_declared_target_form_and_coverage_level() {
    let scope_target = || ForgetTarget::Scope(user_scope());
    let token = CancellationToken::new();

    let (service, client) = new_client(Service::new(
        vec![ForgetTargetKind::Scope],
        vec![ForgetLevel::Suppress],
    ));
    let receipt = client
        .forget(
            &forget_request(scope_target(), ForgetLevel::Suppress),
            &token,
        )
        .await
        .unwrap();
    assert_eq!(
        receipt,
        Service::receipt(
            "f1",
            Some(ForgetCoverage {
                achieved: vec![ForgetLevel::Suppress],
                remaining: vec![],
            })
        )
    );
    assert_eq!(service.calls.load(Ordering::SeqCst), 1);

    // Declared level, undeclared target form.
    let (service, client) = new_client(Service::new(
        vec![ForgetTargetKind::Item],
        vec![ForgetLevel::Suppress],
    ));
    let error = client
        .forget(
            &forget_request(scope_target(), ForgetLevel::Suppress),
            &token,
        )
        .await
        .unwrap_err();
    assert_eq!(error, Error::new(ErrorKind::Unsupported));
    assert_eq!(service.calls.load(Ordering::SeqCst), 0);

    // Declared target form, undeclared level.
    let (service, client) = new_client(Service::new(
        vec![ForgetTargetKind::Scope],
        vec![ForgetLevel::Suppress],
    ));
    let error = client
        .forget(
            &forget_request(scope_target(), ForgetLevel::DeleteActive),
            &token,
        )
        .await
        .unwrap_err();
    assert_eq!(error, Error::new(ErrorKind::Unsupported));
    assert_eq!(service.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn guard_admits_reports_the_default_guard_decision() {
    let (_, client) = new_client(Service::new(
        vec![ForgetTargetKind::Scope],
        vec![ForgetLevel::Suppress],
    ));
    assert!(client.guard_admits(&serde_json::json!({"note": "use tabs"})));
    assert!(!client.guard_admits(&serde_json::json!({"note": "password=hunter2"})));
}

/// A client whose guard is a fresh `Recorder`, with the calls made while the
/// description was rechecked removed.
fn recording_client() -> (Arc<Recorder>, Client) {
    let recorder = Arc::new(Recorder::default());
    let (_, client) = new_client(Service::new(
        vec![ForgetTargetKind::Scope],
        vec![ForgetLevel::Suppress],
    ));
    let client = client.with_guard(recorder.clone()).unwrap();
    recorder.calls.lock().unwrap().clear();
    (recorder, client)
}

/// Lengths of the fields in each guard call.
fn chunk_lengths(recorder: &Recorder) -> Vec<Vec<usize>> {
    recorder
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|call| call.iter().map(|(_, value)| value.len()).collect())
        .collect()
}

#[test]
fn guard_chunks_hold_at_most_the_byte_limit() {
    let max = MAX_GUARD_BYTES;
    let half = max / 2;
    // (field lengths, expected field lengths per guard call)
    let cases: [(Vec<usize>, Vec<Vec<usize>>); 5] = [
        (vec![3, 4], vec![vec![3, 4]]),
        (vec![max], vec![vec![max]]),
        (vec![half, half], vec![vec![half, half]]),
        (vec![half, half + 1], vec![vec![half], vec![half + 1]]),
        (
            vec![40 * 1024, 40 * 1024, 1],
            vec![vec![40 * 1024], vec![40 * 1024, 1]],
        ),
    ];
    for (lengths, expected) in cases {
        let (recorder, client) = recording_client();
        let values: Vec<String> = lengths.iter().map(|length| "x".repeat(*length)).collect();
        assert!(client.guard_admits(&values), "lengths {lengths:?}");
        assert_eq!(chunk_lengths(&recorder), expected, "lengths {lengths:?}");
    }
}

#[test]
fn guard_rejects_a_field_over_the_byte_limit_without_calling_the_guard() {
    let (recorder, client) = recording_client();
    assert!(!client.guard_admits(&vec!["x".repeat(MAX_GUARD_BYTES + 1)]));
    assert_eq!(chunk_lengths(&recorder), Vec::<Vec<usize>>::new());
}

#[test]
fn guard_chunks_hold_at_most_the_field_limit() {
    let (recorder, client) = recording_client();
    let values = vec!["v".to_owned(); MAX_GUARD_FIELDS + 1];
    assert!(client.guard_admits(&values));
    assert_eq!(
        chunk_lengths(&recorder),
        vec![vec![1; MAX_GUARD_FIELDS], vec![1]]
    );
}

#[test]
fn guard_receives_field_names_and_metadata_keys() {
    let (recorder, client) = recording_client();
    assert!(client.guard_admits(&serde_json::json!({"metadata": {"note": "v"}})));
    let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
    assert_eq!(
        *recorder.calls.lock().unwrap(),
        vec![vec![pair("metadata key", "note"), pair("note", "v")]]
    );
}

#[test]
fn guard_fields_push_keys_only_for_the_metadata_object() {
    let mut fields = Vec::new();
    guard_fields(
        &serde_json::json!({"query": "q", "metadata": {"topic": "editor"}}),
        "memory",
        &mut fields,
    );
    let mut pairs: Vec<_> = fields
        .into_iter()
        .map(|field| (field.name, field.value, field.opaque))
        .collect();
    pairs.sort();
    let triple = |name: &str, value: &str| (name.to_owned(), value.to_owned(), false);
    assert_eq!(
        pairs,
        vec![
            triple("metadata key", "topic"),
            triple("query", "q"),
            triple("topic", "editor"),
        ]
    );
}

fn source(role: &str) -> SourceRef {
    SourceRef {
        id: "source-1".into(),
        role: role.into(),
        occurred_at: None,
        trust: Trust::Local,
    }
}

#[test]
fn observation_roles_map_to_grant_input_classes() {
    for (role, class) in [
        ("user", "message"),
        ("assistant", "message"),
        ("system", "message"),
        ("message", "message"),
        ("tool_call", "message"),
        ("context", "message"),
        ("tool", "tool_result"),
        ("tool_result", "tool_result"),
        ("task", "task"),
    ] {
        assert_eq!(input_class(&source(role)), Ok(class), "role {role}");
    }
    for role in ["explicit_memory", "other", ""] {
        assert_eq!(
            input_class(&source(role)),
            Err(Error::new(ErrorKind::Unauthorized)),
            "role {role}"
        );
    }
}

#[tokio::test]
async fn observe_is_admitted_only_under_the_class_of_its_source_role() {
    let token = CancellationToken::new();
    for (role, class) in [
        ("user", "message"),
        ("tool", "tool_result"),
        ("task", "task"),
    ] {
        for granted in ["message", "tool_result", "task"] {
            let service = Arc::new(Service::new(
                vec![ForgetTargetKind::Scope],
                vec![ForgetLevel::Suppress],
            ));
            let client = Client::new(service.clone(), grant(&[granted])).unwrap();
            let request = ObserveRequest {
                context: context(),
                request_id: "o1".into(),
                observations: vec![Observation {
                    event_id: "event-1".into(),
                    content: Content::Text("hello".into()),
                    source: source(role),
                }],
            };
            let result = client.observe(&request, &token).await;
            if granted == class {
                assert_eq!(result, Ok(Service::receipt("o1", None)), "role {role}");
                assert_eq!(service.calls.load(Ordering::SeqCst), 1);
            } else {
                assert_eq!(
                    result,
                    Err(Error::new(ErrorKind::Unauthorized)),
                    "role {role}, grant {granted}"
                );
                assert_eq!(service.calls.load(Ordering::SeqCst), 0);
            }
        }
    }
}
