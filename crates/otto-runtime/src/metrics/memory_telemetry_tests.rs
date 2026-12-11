use std::{fs, sync::Arc, time::Duration};

use otto_core::{
    agent::memory::{MemoryOutcome, MemoryStage},
    memory::{
        Capability, Error, ErrorDiagnostic, ErrorKind, MemoryContext, MemoryService, Operation,
        Origin, RecallRequest, RecallResult, Scope, ServiceDescription,
    },
    operation::OperationControl,
};
use otto_platform::log::Logger;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::memory::observe_memory;
use super::{Metrics, memory_observer};
use crate::memory::client::Client;

const QUERY: &str = "synthetic-recall-query-sentinel";
const SESSION: &str = "synthetic-recall-session-sentinel";
const SERVICE_DETAIL: &str = "synthetic-service-error-detail-sentinel";

struct FailingRecall(ErrorDiagnostic);

#[async_trait::async_trait]
impl MemoryService for FailingRecall {
    fn describe(&self) -> ServiceDescription {
        let mut description = ServiceDescription::new("fixture-memory".into());
        description
            .capabilities
            .push(Capability::new(Operation::Recall));
        description
    }

    async fn recall(
        &self,
        request: &RecallRequest,
        _: &dyn OperationControl,
    ) -> otto_core::memory::Result<RecallResult> {
        assert_eq!(request.query, QUERY);
        assert_eq!(request.context.session_id.as_deref(), Some(SESSION));
        Err(Error {
            kind: ErrorKind::Unavailable,
            detail: SERVICE_DETAIL,
            diagnostic: Some(self.0),
        })
    }
}

#[tokio::test]
async fn client_diagnostics_survive_without_private_details_in_serialized_sinks() {
    let home = tempfile::tempdir().unwrap();
    let logger = Arc::new(Logger::new(Box::new(std::io::sink())));
    logger.enable_diagnostics(home.path(), "test").unwrap();
    let observe = memory_observer(logger);
    let request = RecallRequest {
        scope_filter: None,
        context: MemoryContext {
            organization_id: None,
            principal: "user/default".into(),
            scopes: vec![Scope {
                namespace: "user".into(),
                id: "default".into(),
            }],
            write_scope: None,
            workspace_id: None,
            session_id: Some(SESSION.into()),
            task_id: None,
            origin: Origin::Human,
        },
        query: QUERY.into(),
        limit: 5,
        token_budget: 100,
    };
    for diagnostic in [ErrorDiagnostic::Timeout, ErrorDiagnostic::Cancelled] {
        let client = Client::new(Arc::new(FailingRecall(diagnostic))).unwrap();
        let error = client
            .recall(&request, &CancellationToken::new())
            .await
            .expect_err("synthetic service returns a typed error");
        assert_eq!(error.kind, ErrorKind::Unavailable);
        assert_eq!(error.detail, Error::new(ErrorKind::Unavailable).detail);
        assert_eq!(error.diagnostic, Some(diagnostic));
        let outcome = match error.diagnostic.expect("client preserved the diagnostic") {
            ErrorDiagnostic::Timeout => MemoryOutcome::Timeout,
            ErrorDiagnostic::Cancelled => MemoryOutcome::Cancelled,
        };
        observe(MemoryStage::Recall, outcome, Some(Duration::from_millis(5)));
    }
    drop(observe);

    let file = fs::read_dir(home.path().join(".otto/logs"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
        .expect("local diagnostic JSONL");
    let log = fs::read_to_string(file).unwrap();
    let prometheus = Metrics::new().render();
    for sentinel in [QUERY, SESSION, SERVICE_DETAIL] {
        assert!(!log.contains(sentinel), "sentinel leaked into JSONL");
        assert!(
            !prometheus.contains(sentinel),
            "sentinel leaked into Prometheus text"
        );
    }
    let events: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|event| event["event"] == "automatic_memory_operation")
        .collect();
    assert_eq!(events.len(), 2);
    for (event, outcome) in events.iter().zip(["timeout", "cancelled"]) {
        assert_eq!(event["stage"], "recall");
        assert_eq!(event["outcome"], outcome);
        assert_eq!(event["duration_seconds"], 0.005);
        assert!(
            sample(
                &prometheus,
                &format!(
                    "otto_memory_operation_duration_seconds_count{{stage=\"recall\",outcome=\"{outcome}\"}}"
                )
            ) > 0.0
        );
    }
}

fn sample(body: &str, key: &str) -> f64 {
    body.lines()
        .filter_map(|line| line.split_once(' '))
        .find_map(|(name, value)| (name == key).then(|| value.parse().unwrap()))
        .unwrap_or(0.0)
}

#[test]
fn native_histogram_serializes_the_synthetic_bucket_distribution() {
    let metrics = Metrics::new();
    let before = metrics.render();
    // Below the first bound, exactly on a bound, between bounds, and overflow.
    for micros in [50, 250, 251, 301_000_000] {
        observe_memory(
            MemoryStage::Recall,
            MemoryOutcome::Failure,
            Some(Duration::from_micros(micros)),
        );
    }
    let after = metrics.render();
    let delta = |key: &str| sample(&after, key) - sample(&before, key);
    let labels = "stage=\"recall\",outcome=\"failure\"";
    for (bound, expected) in [
        ("0.0001", 1.0),
        ("0.00025", 2.0),
        ("0.0005", 3.0),
        ("300", 3.0),
        ("+Inf", 4.0),
    ] {
        let key =
            format!("otto_memory_operation_duration_seconds_bucket{{{labels},le=\"{bound}\"}}");
        assert_eq!(
            delta(&key),
            expected,
            "cumulative bucket at {bound} seconds"
        );
    }
    assert_eq!(
        delta(&format!("otto_memory_operations_total{{{labels}}}")),
        4.0
    );
    assert_eq!(
        delta(&format!(
            "otto_memory_operation_duration_seconds_count{{{labels}}}"
        )),
        4.0
    );
    let sum = delta(&format!(
        "otto_memory_operation_duration_seconds_sum{{{labels}}}"
    ));
    assert!((sum - 301.000551).abs() < 1e-9, "unexpected sum: {sum}");
}
