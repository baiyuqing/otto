//! Local memory timing as observed from ordinary Agent::run turns.
use super::*;
use crate::agent::budget::MonotonicClock;
use crate::agent::memory::{MemoryErrorKind, MemoryOutcome, MemoryStage, MemoryTelemetry};
use std::time::Duration;

#[derive(Debug, Default)]
struct TickClock(AtomicUsize);
impl MonotonicClock for TickClock {
    fn elapsed(&self) -> Duration {
        Duration::from_millis(self.0.fetch_add(1, Ordering::SeqCst) as u64)
    }
}

type Sample = (MemoryStage, MemoryOutcome, Option<Duration>);
const TICK: Option<Duration> = Some(Duration::from_millis(1));

async fn samples(
    memory: Option<Arc<dyn MemoryRecall + Send + Sync>>,
    turns: Vec<Turn>,
) -> Vec<Sample> {
    let log = Arc::new(Mutex::new(Vec::new()));
    let capture = Arc::clone(&log);
    let opts = Options {
        memory,
        memory_telemetry: Some(MemoryTelemetry {
            clock: Arc::new(TickClock::default()),
            observe: Arc::new(move |s, o, d| capture.lock().unwrap().push((s, o, d))),
        }),
        ..options()
    };
    let agent = Agent::new(
        FakeProvider::new(turns),
        EchoExecutor::default(),
        MemorySession::new(),
        opts,
    );
    agent
        .run("synthetic query", &mut |_| {}, &CancellationToken::new())
        .await
        .expect("ordinary turn continues");
    log.lock().unwrap().clone()
}

#[tokio::test]
async fn tool_turn_times_one_recall_one_render_and_each_lifecycle_call() {
    use MemoryOutcome::Success;
    use MemoryStage::*;
    let memory = FakeMemory::with_records(memory_context::one_record());
    let got = samples(
        Some(Arc::new(memory)),
        vec![Turn::tool_call("c1", r#"{"value":1}"#), Turn::text("ok")],
    )
    .await;
    assert_eq!(
        got,
        [
            (Recall, Success, TICK),
            (Render, Success, TICK),
            (Lifecycle, Success, TICK),
            (Lifecycle, Success, TICK)
        ]
    );
}

#[tokio::test]
async fn absent_binding_skips_without_a_duration_or_downstream_samples() {
    assert_eq!(
        samples(None, vec![Turn::text("ok")]).await,
        [(MemoryStage::Recall, MemoryOutcome::Skipped, None)]
    );
}

struct TypedError {
    kind: MemoryErrorKind,
    at_lifecycle: bool,
}
impl TypedError {
    fn error(&self) -> MemoryError {
        MemoryError::new(self.kind, "same synthetic message".into())
    }
}
#[async_trait::async_trait]
impl MemoryRecall for TypedError {
    async fn recall(
        &self,
        _: &RecallRequest,
        _: &CancellationToken,
    ) -> Result<RecallResult, MemoryError> {
        if self.at_lifecycle {
            Ok(RecallResult {
                records: memory_context::one_record(),
                used_tokens: 1,
                project: None,
            })
        } else {
            Err(self.error())
        }
    }
    async fn lifecycle(
        &self,
        _: &[String],
        _: &CancellationToken,
    ) -> Result<Vec<RecordLifecycle>, MemoryError> {
        Err(self.error())
    }
}

#[tokio::test]
async fn typed_errors_are_timed_at_the_failing_stage_without_parsing_messages() {
    use MemoryOutcome::Success;
    use MemoryStage::*;
    for (kind, outcome) in [
        (MemoryErrorKind::Failure, MemoryOutcome::Failure),
        (MemoryErrorKind::Timeout, MemoryOutcome::Timeout),
        (MemoryErrorKind::Cancelled, MemoryOutcome::Cancelled),
    ] {
        for at_lifecycle in [false, true] {
            let got = samples(
                Some(Arc::new(TypedError { kind, at_lifecycle })),
                vec![Turn::text("ok")],
            )
            .await;
            let want = if at_lifecycle {
                vec![
                    (Recall, Success, TICK),
                    (Render, Success, TICK),
                    (Lifecycle, outcome, TICK),
                ]
            } else {
                vec![(Recall, outcome, TICK)]
            };
            assert_eq!(got, want);
        }
    }
}
