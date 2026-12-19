use super::*;
use crate::driver::{Clock, Silent, Submit};
use crate::engine::{Attempt, Outcome, RunPhase, Work};
use crate::sqlite::SqliteStore;
use crate::store::Run;
use crate::validate::Bundle;
use otto_core::model::RetrySafety;
use std::sync::atomic::{AtomicUsize, Ordering};

struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> i64 {
        1_000
    }
}

/// Counts its attempts. With `linger`, an attempt waits for cancellation
/// and then takes `linger` more to end, so a driver that shuts down
/// releases its lease only after that time.
struct LingeringExecutor {
    linger: Option<Duration>,
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Executor for LingeringExecutor {
    fn safety(&self, _: &Work) -> RetrySafety {
        RetrySafety::NonIdempotent
    }

    async fn execute(&self, _: &Run, attempt: &Attempt, cancel: &CancellationToken) -> Outcome {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let Some(linger) = self.linger else {
            return Outcome::Succeeded {
                result: format!("done {}", attempt.node),
            };
        };
        cancel.cancelled().await;
        tokio::time::sleep(linger).await;
        Outcome::Errored {
            message: "canceled".into(),
            transient: true,
        }
    }
}

const FLOW: &str = "apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: t }
spec:
  entrypoint: main
  templates:
  - name: main
    steps: [[{ name: a, template: work }]]
  - name: work
    tool: { name: mcp__api__create, arguments: {} }
";

fn worker(linger: Option<Duration>) -> (Worker, Arc<LingeringExecutor>, String) {
    let service = Arc::new(Service {
        store: Arc::new(SqliteStore::open_in_memory().unwrap()),
        clock: Arc::new(FixedClock),
        workspace: "/ws".into(),
        owner: "worker".into(),
    });
    let id = service
        .submit(Submit {
            bundle: Bundle {
                document: crate::spec::parse(FLOW).unwrap(),
                refs: Default::default(),
            },
            parameters: Default::default(),
            idempotency_key: String::new(),
        })
        .unwrap()
        .run()
        .id
        .clone();
    let executor = Arc::new(LingeringExecutor {
        linger,
        calls: AtomicUsize::new(0),
    });
    let worker = Worker {
        service,
        executor: executor.clone(),
        notifier: Arc::new(Silent),
        wake: Arc::new(Notify::new()),
    };
    (worker, executor, id)
}

#[tokio::test(start_paused = true)]
async fn the_worker_drives_a_submitted_run_to_its_end() {
    let (worker, executor, id) = worker(None);
    let service = Arc::clone(&worker.service);
    let shutdown = CancellationToken::new();
    let running = tokio::spawn(worker.run(shutdown.clone()));
    let mut phase = RunPhase::Running;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        phase = service.get(&id).unwrap().state.phase;
        if phase.is_final() {
            break;
        }
    }
    assert_eq!(phase, RunPhase::Succeeded);
    assert_eq!(executor.calls.load(Ordering::SeqCst), 1);
    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(10), running)
        .await
        .expect("the worker stops on shutdown")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn on_shutdown_the_worker_waits_until_its_runs_release_their_leases() {
    let (worker, executor, id) = worker(Some(Duration::from_secs(1)));
    let service = Arc::clone(&worker.service);
    let shutdown = CancellationToken::new();
    let running = tokio::spawn(worker.run(shutdown.clone()));
    for _ in 0..100 {
        if executor.calls.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        executor.calls.load(Ordering::SeqCst),
        1,
        "the run is driven"
    );
    // Let the worker scan again while the run is still driven.
    tokio::time::sleep(SCAN * 2).await;
    assert_eq!(executor.calls.load(Ordering::SeqCst), 1, "driven once");
    let now = service.clock.now_ms();
    assert!(service.store.orphaned("/ws", now).unwrap().is_empty());
    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(10), running)
        .await
        .expect("the worker stops on shutdown")
        .unwrap();
    assert_eq!(
        service.store.orphaned("/ws", now).unwrap(),
        [id],
        "the lease was released before the worker returned"
    );
}
