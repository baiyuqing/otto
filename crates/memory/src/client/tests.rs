use super::*;
use std::collections::BTreeMap;
use std::sync::{Mutex, atomic::AtomicUsize};
use tokio_util::sync::CancellationToken;

struct Fake {
    description: ServiceDescription,
    calls: AtomicUsize,
    close_calls: AtomicUsize,
    recall: Option<RecallResult>,
    lifecycle: Option<LifecycleResult>,
    completion: Completion,
    fail_close: bool,
    bad_receipt: bool,
    remember_reference: Option<MemoryRef>,
    remember_contexts: Mutex<Vec<MemoryContext>>,
}
impl Fake {
    fn new(operations: &[Operation]) -> Self {
        let mut capabilities = vec![Capability::new(Operation::Recall)];
        capabilities.extend(
            operations
                .iter()
                .copied()
                .filter(|operation| *operation != Operation::Recall)
                .map(|operation| {
                    let mut capability = Capability::new(operation);
                    capability.supports_delegated_learning = true;
                    if matches!(operation, Operation::Remember) {
                        capability.effects = vec![Effect::ChangeMemory];
                    }
                    capability
                }),
        );
        Self {
            description: ServiceDescription {
                identity: "fake-service".into(),
                encryption_at_rest: None,
                version: 1,
                capabilities,
            },
            calls: AtomicUsize::new(0),
            close_calls: AtomicUsize::new(0),
            recall: None,
            lifecycle: None,
            completion: Completion::Complete,
            fail_close: false,
            bad_receipt: false,
            remember_reference: None,
            remember_contexts: Mutex::new(vec![]),
        }
    }
    fn receipt(&self, request_id: &str) -> Receipt {
        Receipt {
            request_id: request_id.into(),
            admission: Admission::Acknowledged,
            completion: self.completion,
            visibility: Visibility::Unknown,
            items: if self.bad_receipt {
                vec![ItemOutcome {
                    reference: None,
                    state: ItemState::Unknown,
                    reason: None,
                }]
            } else if let Some(reference) = &self.remember_reference {
                vec![ItemOutcome {
                    reference: Some(reference.clone()),
                    state: ItemState::Applied,
                    reason: None,
                }]
            } else {
                vec![]
            },
            forget_coverage: None,
        }
    }
}
#[async_trait::async_trait]
impl MemoryService for Fake {
    fn describe(&self) -> ServiceDescription {
        self.description.clone()
    }
    async fn recall(&self, _: &RecallRequest, _: &dyn OperationControl) -> Result<RecallResult> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.recall.clone().unwrap_or(RecallResult {
            items: vec![],
            used_tokens: Some(0),
            coverage: Coverage::Unknown,
        }))
    }
    async fn lifecycle(
        &self,
        _: &LifecycleRequest,
        _: &dyn OperationControl,
    ) -> Result<LifecycleResult> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self
            .lifecycle
            .clone()
            .unwrap_or(LifecycleResult { items: vec![] }))
    }
    async fn remember(
        &self,
        request: &RememberRequest,
        _: &dyn OperationControl,
    ) -> Result<Receipt> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.remember_contexts
            .lock()
            .unwrap()
            .push(request.context.clone());
        Ok(self.receipt(&request.request_id))
    }
    async fn observe(&self, request: &ObserveRequest, _: &dyn OperationControl) -> Result<Receipt> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.receipt(&request.request_id))
    }
    async fn close(&self, _: &dyn OperationControl) -> Result<()> {
        self.close_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_close {
            Err(err(ErrorKind::OutcomeUnknown))
        } else {
            Ok(())
        }
    }
}
fn context(origin: Origin) -> MemoryContext {
    let scope = Scope {
        namespace: "user".into(),
        id: "u1".into(),
    };
    MemoryContext {
        principal: "human".into(),
        scopes: vec![scope.clone()],
        write_scope: Some(scope),
        workspace_id: None,
        session_id: None,
        task_id: None,
        origin,
    }
}
fn remember(origin: Origin) -> RememberRequest {
    RememberRequest {
        key: None,
        context: context(origin),
        request_id: "r1".into(),
        content: Content::Text("use tabs".into()),
        target: None,
        metadata: BTreeMap::new(),
    }
}
fn grant() -> LearningGrant {
    LearningGrant {
        scopes: context(Origin::Human).scopes,
        input_classes: vec!["explicit_memory".into()],
        background: false,
    }
}
fn recall_request() -> RecallRequest {
    RecallRequest {
        scope_filter: None,
        context: context(Origin::Model),
        query: "tabs".into(),
        limit: 10,
        token_budget: 1000,
    }
}

#[test]
fn injected_exact_guard_rechecks_description_without_remote_effects() {
    let captured_secret = "captured-secret-value".to_owned();
    let mut raw = Fake::new(&[Operation::Remember]);
    raw.description.identity = captured_secret.clone();
    let fake = Arc::new(raw);
    let client = Client::new(fake.clone(), grant()).unwrap();
    let guard = Arc::new(
        super::super::guard::ExactGuard::new(std::slice::from_ref(&captured_secret)).unwrap(),
    );
    let error = match client.with_guard(guard) {
        Ok(_) => panic!("captured secret must be rejected"),
        Err(error) => error,
    };
    assert_eq!(error.kind, ErrorKind::Rejected);
    assert_eq!(error.detail, Error::new(ErrorKind::Rejected).detail);
    assert!(!error.to_string().contains(&captured_secret));
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    assert_eq!(fake.close_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn rejects_sensitive_content_and_metadata_before_remember() {
    let token = CancellationToken::new();
    let fake = Arc::new(Fake::new(&[Operation::Remember]));
    let client = Client::new(fake.clone(), grant()).unwrap();
    for (body, key, value) in [
        ("我的密码是示例", "topic", "editor"),
        ("tabs", "provider_api_key", "example"),
        ("tabs", "privateKey", "example"),
        ("tabs", "note", "私钥：示例"),
        ("tabs", "note", "API key is example"),
        ("tabs", "password", "example"),
    ] {
        let mut request = remember(Origin::Human);
        request.content = Content::Text(body.into());
        request.metadata.insert(key.into(), value.into());
        let error = client.remember(&request, &token).await.unwrap_err();
        assert_eq!(error.kind, ErrorKind::Rejected);
        assert_eq!(error.detail, Error::new(ErrorKind::Rejected).detail);
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);

    let mut request = remember(Origin::Human);
    request
        .metadata
        .insert("topic".into(), "password manager".into());
    client.remember(&request, &token).await.unwrap();
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn rejects_unsupported_background_and_canceled_calls_before_service() {
    let token = CancellationToken::new();
    let fake = Arc::new(Fake::new(&[]));
    let client = Client::new(fake.clone(), grant()).unwrap();
    assert_eq!(
        client
            .remember(&remember(Origin::Human), &token)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
    let mut raw = Fake::new(&[Operation::Remember]);
    raw.description.capabilities[1]
        .effects
        .push(Effect::BackgroundEvolution);
    let fake = Arc::new(raw);
    let client = Client::new(fake.clone(), grant()).unwrap();
    let mut request = remember(Origin::Model);
    request.metadata.insert("approved".into(), "true".into());
    assert_eq!(
        client.remember(&request, &token).await.unwrap_err().kind,
        ErrorKind::Unauthorized
    );
    assert_eq!(
        client
            .remember(&remember(Origin::Human), &token)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Unauthorized
    );
    token.cancel();
    assert_eq!(
        client
            .recall(&recall_request(), &token)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Canceled
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn learning_requires_declared_input_scopes_and_background_permission() {
    let token = CancellationToken::new();
    let fake = Arc::new(Fake::new(&[Operation::Remember, Operation::Observe]));
    let client = Client::new(fake.clone(), grant()).unwrap();
    client
        .remember(&remember(Origin::Model), &token)
        .await
        .unwrap();
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    let mut wrong = remember(Origin::Human);
    wrong.context.scopes[0].id = "other".into();
    wrong.context.write_scope = Some(wrong.context.scopes[0].clone());
    assert_eq!(
        client.remember(&wrong, &token).await.unwrap_err().kind,
        ErrorKind::Unauthorized
    );
    let observe = ObserveRequest {
        context: context(Origin::Model),
        request_id: "o1".into(),
        observations: vec![Observation {
            event_id: "event-1".into(),
            content: Content::Text("hello".into()),
            source: SourceRef {
                id: "source-1".into(),
                role: "user".into(),
                occurred_at: None,
                trust: Trust::Local,
            },
        }],
    };
    assert_eq!(
        client.observe(&observe, &token).await.unwrap_err().kind,
        ErrorKind::Unauthorized
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    let mut raw = Fake::new(&[Operation::Remember]);
    raw.description.capabilities[1]
        .effects
        .push(Effect::BackgroundEvolution);
    let fake = Arc::new(raw);
    let client = Client::new(fake.clone(), grant()).unwrap();
    assert_eq!(
        client
            .remember(&remember(Origin::Model), &token)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Unauthorized
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn validates_returned_scopes_and_rejects_secrets() {
    let token = CancellationToken::new();
    let mut raw = Fake::new(&[Operation::Remember]);
    raw.recall = Some(RecallResult {
        items: vec![RecallItem {
            reference: Some(MemoryRef {
                service: "fake-service".into(),
                scope: Scope {
                    namespace: "user".into(),
                    id: "other".into(),
                },
                id: "item-1".into(),
                revision: None,
            }),
            content: Content::Text("plain".into()),
            sources: vec![],
            effective_at: None,
            metadata: BTreeMap::new(),
        }],
        used_tokens: None,
        coverage: Coverage::Complete,
    });
    let fake = Arc::new(raw);
    let client = Client::new(fake.clone(), grant()).unwrap();
    assert_eq!(
        client
            .recall(&recall_request(), &token)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Unauthorized
    );
    let mut secret = remember(Origin::Human);
    secret
        .metadata
        .insert("note".into(), "password=hunter2".into());
    assert_eq!(
        client.remember(&secret, &token).await.unwrap_err().kind,
        ErrorKind::Rejected
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unknown_partial_results_and_failed_close_keep_their_actual_state() {
    for completion in [Completion::Partial, Completion::Unknown] {
        let mut raw = Fake::new(&[Operation::Remember]);
        raw.completion = completion;
        raw.fail_close = true;
        let fake = Arc::new(raw);
        let client = Client::new(fake.clone(), grant()).unwrap();
        let token = CancellationToken::new();
        let receipt = client
            .remember(&remember(Origin::Human), &token)
            .await
            .unwrap();
        assert_eq!(receipt.completion, completion);
        assert_eq!(receipt.visibility, Visibility::Unknown);
        assert_eq!(
            client.close(&token).await.unwrap_err().kind,
            ErrorKind::OutcomeUnknown
        );
        assert_eq!(
            client.close(&token).await.unwrap_err().kind,
            ErrorKind::OutcomeUnknown
        );
        assert_eq!(fake.close_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            client
                .recall(&recall_request(), &token)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::Closed
        );
    }
}

#[tokio::test]
async fn invalid_completion_and_secret_output_are_not_accepted() {
    let token = CancellationToken::new();
    let mut raw = Fake::new(&[Operation::Remember]);
    raw.bad_receipt = true;
    let fake = Arc::new(raw);
    let client = Client::new(fake.clone(), grant()).unwrap();
    assert_eq!(
        client
            .remember(&remember(Origin::Human), &token)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::InvalidInput
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    let mut raw = Fake::new(&[]);
    raw.recall = Some(RecallResult {
        items: vec![RecallItem {
            reference: None,
            content: Content::Text("password=hunter2".into()),
            sources: vec![],
            effective_at: None,
            metadata: BTreeMap::new(),
        }],
        used_tokens: None,
        coverage: Coverage::Unknown,
    });
    let client = Client::new(Arc::new(raw), grant()).unwrap();
    assert_eq!(
        client
            .recall(&recall_request(), &token)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Rejected
    );
}

#[tokio::test]
async fn workspace_learning_grant_preserves_read_authority_and_narrows_write() {
    let workspace = Scope {
        namespace: "workspace".into(),
        id: "project-1".into(),
    };
    let fake = Arc::new(Fake::new(&[Operation::Remember]));
    let client = Client::new(
        fake.clone(),
        LearningGrant {
            scopes: vec![workspace.clone()],
            input_classes: vec!["explicit_memory".into()],
            background: false,
        },
    )
    .unwrap();
    let mut request = remember(Origin::Model);
    request.context.scopes.push(workspace.clone());
    request.context.write_scope = Some(workspace.clone());
    client
        .remember(&request, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        fake.remember_contexts.lock().unwrap()[0].scopes,
        vec![workspace]
    );
    assert_eq!(request.context.scopes.len(), 2);
}

#[tokio::test]
async fn workspace_write_cannot_return_user_scope_effect() {
    let workspace = Scope {
        namespace: "workspace".into(),
        id: "project-1".into(),
    };
    let mut raw = Fake::new(&[Operation::Remember]);
    raw.remember_reference = Some(MemoryRef {
        service: "fake-service".into(),
        scope: context(Origin::Human).scopes[0].clone(),
        id: "user-effect".into(),
        revision: Some("1".into()),
    });
    let fake = Arc::new(raw);
    let client = Client::new(
        fake.clone(),
        LearningGrant {
            scopes: vec![workspace.clone()],
            input_classes: vec!["explicit_memory".into()],
            background: false,
        },
    )
    .unwrap();
    let mut request = remember(Origin::Model);
    request.context.scopes.push(workspace.clone());
    request.context.write_scope = Some(workspace.clone());
    assert_eq!(
        client
            .remember(&request, &CancellationToken::new())
            .await
            .unwrap_err()
            .kind,
        ErrorKind::Unauthorized
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        fake.remember_contexts.lock().unwrap()[0].scopes,
        vec![workspace]
    );
}

fn lifecycle_request(ids: &[&str]) -> LifecycleRequest {
    LifecycleRequest {
        context: context(Origin::Model),
        ids: ids.iter().map(|id| id.to_string()).collect(),
    }
}

#[tokio::test]
async fn lifecycle_requires_the_declared_capability_before_calling_the_service() {
    let fake = Arc::new(Fake::new(&[]));
    let client = Client::new(fake.clone(), grant()).unwrap();
    let error = client
        .lifecycle(&lifecycle_request(&["a"]), &CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(fake.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn lifecycle_returns_a_validated_result_and_rejects_invalid_ones() {
    let token = CancellationToken::new();
    let item = |id: &str| LifecycleItem {
        id: id.into(),
        state: LifecycleState::Retracted,
        revision: Some("2".into()),
        replacement_id: None,
    };
    let mut raw = Fake::new(&[Operation::Lifecycle]);
    raw.lifecycle = Some(LifecycleResult {
        items: vec![item("a")],
    });
    let fake = Arc::new(raw);
    let client = Client::new(fake.clone(), grant()).unwrap();
    let result = client
        .lifecycle(&lifecycle_request(&["a", "b"]), &token)
        .await
        .unwrap();
    assert_eq!(result.items, vec![item("a")]);
    // An invalid request never reaches the service.
    for ids in [vec![], vec!["a", "a"], vec!["has space"]] {
        assert_eq!(
            client
                .lifecycle(&lifecycle_request(&ids), &token)
                .await
                .unwrap_err()
                .kind,
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    // An id the request did not ask for is rejected.
    assert_eq!(
        client
            .lifecycle(&lifecycle_request(&["b"]), &token)
            .await
            .unwrap_err()
            .kind,
        ErrorKind::InvalidInput
    );
}

#[tokio::test]
async fn lifecycle_rejects_a_secret_in_the_returned_replacement_id() {
    let mut raw = Fake::new(&[Operation::Lifecycle]);
    raw.lifecycle = Some(LifecycleResult {
        items: vec![LifecycleItem {
            id: "a".into(),
            state: LifecycleState::Superseded,
            revision: None,
            replacement_id: Some("password=hunter2".into()),
        }],
    });
    let client = Client::new(Arc::new(raw), grant()).unwrap();
    let error = client
        .lifecycle(&lifecycle_request(&["a"]), &CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Rejected);
}
