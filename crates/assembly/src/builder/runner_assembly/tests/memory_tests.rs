//! Automatic memory of the main agent: the binding of an injected service
//! only while memory is usable, the configured recall limit and token
//! budget, and the timing records of each memory operation.

use super::*;
use otto_core::memory::{
    Capability, Coverage, MemoryService, Operation, RecallRequest, RecallResult, ServiceDescription,
};

/// A recall-only memory service that records each recall request and
/// returns no items.
#[derive(Default)]
struct RecordingMemory {
    recalls: Mutex<Vec<RecallRequest>>,
}

impl RecordingMemory {
    /// The `(limit, token_budget)` of every recall request so far.
    fn bounds(&self) -> Vec<(usize, usize)> {
        self.recalls
            .lock()
            .unwrap()
            .iter()
            .map(|request| (request.limit, request.token_budget))
            .collect()
    }
}

#[async_trait::async_trait]
impl MemoryService for RecordingMemory {
    fn describe(&self) -> ServiceDescription {
        ServiceDescription {
            identity: "recording-memory".into(),
            version: 1,
            capabilities: vec![Capability::new(Operation::Recall)],
            encryption_at_rest: None,
        }
    }

    async fn recall(
        &self,
        request: &RecallRequest,
        _control: &dyn OperationControl,
    ) -> otto_core::memory::Result<RecallResult> {
        self.recalls.lock().unwrap().push(request.clone());
        Ok(RecallResult {
            items: Vec::new(),
            used_tokens: None,
            coverage: Coverage::Complete,
        })
    }
}

/// A builder with `service` injected, a recall limit of 3 and a recall
/// token budget of 300, and memory marked usable or not.
fn memory_builder(root: &Path, service: &Arc<RecordingMemory>, usable: bool) -> Builder {
    let mut builder = builder(root);
    crate::fixtures::wire_memory_service(
        &mut builder,
        root,
        Arc::clone(service) as Arc<dyn MemoryService>,
    );
    let memory = &mut builder.shared_mut().memory;
    memory.recall_limit = 3;
    memory.recall_token_budget = 300;
    memory.usable = usable;
    builder
}

#[tokio::test]
async fn a_turn_recalls_with_the_configured_limit_and_token_budget() {
    let dir = tempfile::tempdir().expect("temp dir");
    let service = Arc::new(RecordingMemory::default());
    let builder = memory_builder(dir.path(), &service, true);
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("done"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-memory");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    run(&runner, "what did we decide about the cache")
        .await
        .expect("turn");

    assert_eq!(service.bounds(), vec![(3, 300)]);
    runner.close();
    session.close_resources().await;
}

/// A client that is present while memory is not usable is not bound to the
/// agent, so a turn recalls nothing.
#[tokio::test]
async fn a_turn_does_not_recall_when_memory_is_not_usable() {
    let dir = tempfile::tempdir().expect("temp dir");
    let service = Arc::new(RecordingMemory::default());
    let builder = memory_builder(dir.path(), &service, false);
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("done"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-memory-off");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    run(&runner, "what did we decide about the cache")
        .await
        .expect("turn");

    assert!(service.bounds().is_empty());
    runner.close();
    session.close_resources().await;
}

/// The skipped recall of a turn without memory is still logged as an
/// `automatic_memory_operation` record.
#[tokio::test]
async fn a_turn_logs_the_timing_record_of_its_recall_stage() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut builder = builder(dir.path());
    let log = crate::fixtures::CapturedLog::default();
    builder.shared_mut().logger = log.logger();
    let _guard = crate::fixtures::register_provider(builder.home.clone(), answering("done"));
    let runtime = runtime(&builder);
    let session = session(&builder, "session-memory-timing");
    let runner = builder
        .build_runner(&session, &runtime)
        .await
        .expect("build runner");
    run(&runner, "hello").await.expect("turn");

    let text = log.text();
    let line = text
        .lines()
        .find(|line| line.contains("automatic_memory_operation") && line.contains("stage=recall"))
        .unwrap_or_else(|| panic!("no recall timing record in {text}"));
    assert!(line.contains("outcome=skipped"), "{line}");
    runner.close();
    session.close_resources().await;
}
