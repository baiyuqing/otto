use super::*;
use crate::sqlite::SqliteStore;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

struct TestClock(AtomicI64);

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Records every attempt it is asked to run; `hang` attempts wait for
/// cancellation, simulating a step in flight when the process dies.
struct FakeExecutor {
    safety: RetrySafety,
    hang: bool,
    calls: Mutex<Vec<String>>,
}

impl FakeExecutor {
    fn new(safety: RetrySafety, hang: bool) -> Arc<Self> {
        Arc::new(Self {
            safety,
            hang,
            calls: Mutex::new(Vec::new()),
        })
    }

    fn keys(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl Executor for FakeExecutor {
    fn safety(&self, _: &Work) -> RetrySafety {
        self.safety
    }

    async fn execute(&self, _: &Run, attempt: &Attempt, cancel: &CancellationToken) -> Outcome {
        self.calls
            .lock()
            .unwrap()
            .push(attempt.idempotency_key.clone());
        if self.hang {
            cancel.cancelled().await;
            return Outcome::Errored {
                message: "canceled".into(),
                transient: true,
            };
        }
        Outcome::Succeeded {
            result: format!("done {}", attempt.node),
        }
    }
}

fn service(store: Arc<dyn Store>, owner: &str, clock: Arc<TestClock>) -> Service {
    Service {
        store,
        clock,
        workspace: "/ws".into(),
        owner: owner.into(),
    }
}

fn submit(service: &Service, key: &str) -> Run {
    let bundle = Bundle {
        document: crate::spec::parse(
            "apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: t }
spec:
  entrypoint: main
  templates:
  - name: main
    steps: [[{ name: a, template: work }], [{ name: b, template: work }]]
  - name: work
    tool: { name: mcp__api__create, arguments: { key: '{{node.idempotencyKey}}' } }
",
        )
        .unwrap(),
        refs: Default::default(),
    };
    service
        .submit(Submit {
            bundle,
            parameters: Default::default(),
            idempotency_key: key.into(),
        })
        .unwrap()
        .run()
        .clone()
}

/// Starts driving, waits until the first attempt is in flight, then stops
/// the process the way a crash or shutdown would.
async fn crash_mid_attempt(service: &Service, id: &str, executor: Arc<FakeExecutor>) {
    let shutdown = CancellationToken::new();
    let drive = service.drive(id, executor.clone(), Arc::new(Silent), &shutdown);
    tokio::pin!(drive);
    loop {
        tokio::select! {
            result = &mut drive => panic!("finished early: {result:?}"),
            () = tokio::time::sleep(Duration::from_millis(10)) => {
                if !executor.keys().is_empty() {
                    break;
                }
            }
        }
    }
    shutdown.cancel();
    drive.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_non_idempotent_step_in_flight_at_a_crash_pauses_and_is_never_repeated() {
    let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().unwrap());
    let clock = Arc::new(TestClock(AtomicI64::new(0)));
    let first = service(Arc::clone(&store), "a", Arc::clone(&clock));
    let run = submit(&first, "");
    let hanging = FakeExecutor::new(RetrySafety::NonIdempotent, true);
    crash_mid_attempt(&first, &run.id, Arc::clone(&hanging)).await;
    assert_eq!(hanging.keys(), [format!("wf-{}-main.a-1", run.id)]);

    // A new process takes over: the step is interrupted, the run pauses,
    // and the executor is not called again.
    let second = service(Arc::clone(&store), "b", Arc::clone(&clock));
    let fresh = FakeExecutor::new(RetrySafety::NonIdempotent, false);
    let shutdown = CancellationToken::new();
    let driving = second.drive(&run.id, fresh.clone(), Arc::new(Silent), &shutdown);
    tokio::pin!(driving);
    tokio::select! {
        result = &mut driving => panic!("a paused run does not finish: {result:?}"),
        () = tokio::time::sleep(Duration::from_secs(5)) => {}
    }
    assert!(fresh.keys().is_empty(), "no automatic repeat");
    let paused = second.get(&run.id).unwrap();
    assert_eq!(paused.state.phase, engine::RunPhase::Paused);
    // Recovery is idempotent.
    let revision = paused.revision;
    assert_eq!(
        second.recover(&run.id, fresh.as_ref()).unwrap().revision,
        revision
    );

    // A human retries: a new attempt with a new key, then the run finishes.
    second
        .decide(&run.id, "main.a", Decision::Retry, Some(revision))
        .unwrap();
    let done = driving.await.unwrap();
    assert_eq!(done.state.phase, engine::RunPhase::Succeeded);
    assert_eq!(
        fresh.keys(),
        [
            format!("wf-{}-main.a-2", run.id),
            format!("wf-{}-main.b-1", run.id)
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_keyed_step_in_flight_at_a_crash_is_replayed_with_the_same_key() {
    let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().unwrap());
    let clock = Arc::new(TestClock(AtomicI64::new(0)));
    let first = service(Arc::clone(&store), "a", Arc::clone(&clock));
    let run = submit(&first, "");
    crash_mid_attempt(
        &first,
        &run.id,
        FakeExecutor::new(RetrySafety::IdempotentWithKey, true),
    )
    .await;

    let second = service(Arc::clone(&store), "b", Arc::clone(&clock));
    let fresh = FakeExecutor::new(RetrySafety::IdempotentWithKey, false);
    let done = second
        .drive(
            &run.id,
            fresh.clone(),
            Arc::new(Silent),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(done.state.phase, engine::RunPhase::Succeeded);
    assert_eq!(
        fresh.keys()[0],
        format!("wf-{}-main.a-1", run.id),
        "the replay reuses the original key"
    );
}

#[tokio::test(start_paused = true)]
async fn a_live_owner_excludes_others_and_an_expired_one_is_taken_over() {
    let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().unwrap());
    let clock = Arc::new(TestClock(AtomicI64::new(0)));
    let a = service(Arc::clone(&store), "a", Arc::clone(&clock));
    let run = submit(&a, "");
    // Owner a claimed the run and then died without releasing it.
    store.claim(&run.id, "a", 0, LEASE_MS).unwrap();
    let b = service(Arc::clone(&store), "b", Arc::clone(&clock));
    let executor = FakeExecutor::new(RetrySafety::NonIdempotent, false);
    let result = b
        .drive(
            &run.id,
            executor.clone(),
            Arc::new(Silent),
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(result.unwrap_err(), Error::Owned);
    clock.0.store(LEASE_MS + 1, Ordering::SeqCst);
    let done = b
        .drive(
            &run.id,
            executor,
            Arc::new(Silent),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(done.state.phase, engine::RunPhase::Succeeded);
}

#[test]
fn api_calls_are_idempotent_and_conditional() {
    let store: Arc<dyn Store> = Arc::new(SqliteStore::open_in_memory().unwrap());
    let clock = Arc::new(TestClock(AtomicI64::new(0)));
    let s = service(store, "a", clock);
    let run = submit(&s, "deploy-42");
    assert_eq!(submit(&s, "deploy-42").id, run.id, "same key, same request");
    let other = Submit {
        bundle: run.bundle.clone(),
        parameters: BTreeMap::new(),
        idempotency_key: "deploy-42".into(),
    };
    let mut changed = other;
    changed.bundle.document.metadata.name = "other".into();
    assert!(
        matches!(s.submit(changed), Err(Error::Conflict(_))),
        "same key, new request"
    );
    assert!(matches!(s.stop(&run.id, Some(99)), Err(Error::Conflict(_))));
    let stopped = s.stop(&run.id, Some(run.revision)).unwrap();
    assert_eq!(
        s.stop(&run.id, None).unwrap().revision,
        stopped.revision,
        "repeat is a no-op"
    );
    assert!(matches!(
        s.decide(&run.id, "main.a", Decision::Approve, None),
        Err(Error::Conflict(_))
    ));
    assert_eq!(s.get("missing"), Err(Error::NotFound));
}
