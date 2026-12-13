//! Tests for the lifecycle query over a fake neutral port service.

use super::selected_memory_tests::{RecallOnly, context, grant};
use super::*;
use otto_agent::memory::{MemoryRecall, RecordStatus};
use otto_core::{memory as port, operation::OperationControl};

/// Answers `lifecycle` from a fixed list of items, optionally fails, and
/// counts calls. `declared` controls whether the description declares the
/// `lifecycle` capability.
struct LifecycleTable {
    items: Vec<port::LifecycleItem>,
    declared: bool,
    error: Option<port::ErrorKind>,
    calls: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl port::MemoryService for LifecycleTable {
    fn describe(&self) -> port::ServiceDescription {
        let mut description = port::ServiceDescription::new("table-service".into());
        description
            .capabilities
            .push(port::Capability::new(port::Operation::Recall));
        if self.declared {
            description
                .capabilities
                .push(port::Capability::new(port::Operation::Lifecycle));
        }
        description
    }
    async fn recall(
        &self,
        _: &port::RecallRequest,
        _: &dyn OperationControl,
    ) -> port::Result<port::RecallResult> {
        Err(port::Error::new(port::ErrorKind::Unsupported))
    }
    async fn lifecycle(
        &self,
        request: &port::LifecycleRequest,
        _: &dyn OperationControl,
    ) -> port::Result<port::LifecycleResult> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(kind) = self.error {
            return Err(port::Error::new(kind));
        }
        Ok(port::LifecycleResult {
            items: self
                .items
                .iter()
                .filter(|item| request.ids.contains(&item.id))
                .cloned()
                .collect(),
        })
    }
}

fn item(
    id: &str,
    state: port::LifecycleState,
    revision: Option<&str>,
    replacement_id: Option<&str>,
) -> port::LifecycleItem {
    port::LifecycleItem {
        id: id.into(),
        state,
        revision: revision.map(Into::into),
        replacement_id: replacement_id.map(Into::into),
    }
}

fn table(items: Vec<port::LifecycleItem>) -> LifecycleTable {
    LifecycleTable {
        items,
        declared: true,
        error: None,
        calls: Default::default(),
    }
}

fn binding_over(table: LifecycleTable) -> (Arc<LifecycleTable>, ServiceBinding) {
    let table = Arc::new(table);
    let client =
        Arc::new(otto_extension::memory::client::Client::new(table.clone(), grant()).unwrap());
    let binding = ServiceBinding {
        client,
        context: context(),
        observes: false,
        closed: AtomicBool::new(false),
    };
    (table, binding)
}

async fn lifecycles(
    binding: &ServiceBinding,
    ids: &[&str],
) -> Vec<otto_agent::memory::RecordLifecycle> {
    let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    binding
        .lifecycle(&ids, &CancellationToken::new())
        .await
        .unwrap()
}

/// Fails when a state maps to the wrong status, when the replacement id or
/// revision is not carried over, or when an id the service does not return is
/// not `Unknown`. Also fails when one call per step becomes several.
#[tokio::test]
async fn port_lifecycle_maps_each_state_to_a_record_status_in_one_call() {
    use port::LifecycleState as S;
    let (table, binding) = binding_over(table(vec![
        item("a", S::Active, Some("1"), None),
        item("b", S::NeedsReview, Some("2"), None),
        item("c", S::Superseded, Some("3"), Some("z")),
        item("d", S::Retracted, Some("4"), None),
        item("e", S::Expired, None, None),
        item("f", S::Forgotten, None, None),
        item("g", S::Superseded, Some("7"), None),
        item("h", S::Unknown, None, None),
    ]));

    let got = lifecycles(
        &binding,
        &["a", "b", "c", "d", "e", "f", "g", "h", "missing"],
    )
    .await;

    let summary: Vec<(&str, Option<&str>, RecordStatus)> = got
        .iter()
        .map(|entry| {
            (
                entry.id.as_str(),
                entry.revision.as_deref(),
                entry.status.clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("a", Some("1"), RecordStatus::Active),
            ("b", Some("2"), RecordStatus::NeedsReview),
            (
                "c",
                Some("3"),
                RecordStatus::Superseded {
                    replacement_id: "z".into()
                }
            ),
            ("d", Some("4"), RecordStatus::Retracted),
            ("e", None, RecordStatus::Expired),
            ("f", None, RecordStatus::Forgotten),
            (
                "g",
                Some("7"),
                RecordStatus::Superseded {
                    replacement_id: String::new()
                }
            ),
            ("h", None, RecordStatus::Unknown),
            ("missing", None, RecordStatus::Unknown),
        ]
    );
    assert_eq!(table.calls.load(Ordering::SeqCst), 1);
}

/// Fails when more ids than `MAX_LIFECYCLE_IDS` are sent in one request, or
/// when an id from any chunk is left unanswered.
#[tokio::test]
async fn port_lifecycle_splits_ids_into_chunks_of_the_request_limit() {
    use port::LifecycleState as S;
    let names: Vec<String> = (0..300).map(|n| format!("id{n}")).collect();
    let items = names
        .iter()
        .map(|name| item(name, S::Active, Some("1"), None))
        .collect();
    let (table, binding) = binding_over(table(items));

    let got = binding
        .lifecycle(&names, &CancellationToken::new())
        .await
        .unwrap();

    assert_eq!(table.calls.load(Ordering::SeqCst), 2);
    assert_eq!(got.len(), 300);
    assert!(got.iter().all(|entry| entry.status == RecordStatus::Active));
}

/// Fails when a service failure other than Unsupported is swallowed.
#[tokio::test]
async fn port_lifecycle_fails_the_call_on_a_service_error() {
    let mut failing = table(vec![]);
    failing.error = Some(port::ErrorKind::Unavailable);
    let (_, binding) = binding_over(failing);

    let error = binding
        .lifecycle(&["ok".to_string()], &CancellationToken::new())
        .await
        .expect_err("service error");

    assert_eq!(
        error.to_string(),
        port::Error::new(port::ErrorKind::Unavailable).to_string()
    );
}

/// Fails when an Unsupported answer from a service that declares `lifecycle`
/// fails the step instead of yielding `Unknown`.
#[tokio::test]
async fn port_lifecycle_answers_unknown_when_the_service_reports_unsupported() {
    let mut unsupported = table(vec![]);
    unsupported.error = Some(port::ErrorKind::Unsupported);
    let (_, binding) = binding_over(unsupported);

    let got = lifecycles(&binding, &["a"]).await;

    assert_eq!(got[0].status, RecordStatus::Unknown);
}

/// Fails when a service that does not declare `lifecycle` is called, or when
/// it does not answer `Unknown` for every id.
#[tokio::test]
async fn port_lifecycle_does_not_call_a_service_that_does_not_declare_it() {
    let mut undeclared = table(vec![item("a", port::LifecycleState::Retracted, None, None)]);
    undeclared.declared = false;
    let (table, binding) = binding_over(undeclared);

    let got = lifecycles(&binding, &["a", "b"]).await;

    assert_eq!(got.len(), 2);
    assert!(
        got.iter()
            .all(|entry| entry.status == RecordStatus::Unknown)
    );
    assert_eq!(table.calls.load(Ordering::SeqCst), 0);
}

/// Fails when a recall-only service makes the call fail instead of answering
/// `Unknown` for every id.
#[tokio::test]
async fn port_lifecycle_answers_unknown_for_a_recall_only_service() {
    let client = Arc::new(
        otto_extension::memory::client::Client::new(Arc::new(RecallOnly::default()), grant())
            .unwrap(),
    );
    let binding = ServiceBinding {
        client,
        context: context(),
        observes: false,
        closed: AtomicBool::new(false),
    };

    let got = lifecycles(&binding, &["a", "b"]).await;

    assert!(
        got.iter()
            .all(|entry| entry.status == RecordStatus::Unknown)
    );
    assert_eq!(got.len(), 2);
}

/// Fails when a closed binding still queries the service.
#[tokio::test]
async fn port_lifecycle_on_a_closed_binding_fails_with_the_closed_error() {
    let (table, binding) = binding_over(table(vec![]));
    binding.closed.store(true, Ordering::SeqCst);

    let error = binding
        .lifecycle(&["a".to_string()], &CancellationToken::new())
        .await
        .expect_err("closed");

    assert_eq!(
        error.to_string(),
        port::Error::new(port::ErrorKind::Closed).to_string()
    );
    assert_eq!(table.calls.load(Ordering::SeqCst), 0);
}
