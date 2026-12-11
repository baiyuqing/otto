//! Completion signalling, early batch exits, start-time prompt budget and
//! cancellation while the driver waits for a permit.

use super::*;

const ONE_STEP: &[u8] = br#"
version = 1
[[steps]]
id = "only"
agent = "worker"
prompt = "only"
"#;

const LIMIT: Duration = Duration::from_secs(30);

fn controller_for(
    store: Arc<Store>,
    source: &[u8],
    executor: Arc<dyn Executor>,
    max_parallel: usize,
) -> (Arc<Controller>, tempfile::TempDir) {
    let transcripts = tempfile::tempdir().expect("transcripts");
    let controller = Controller::new(
        store,
        Catalog::from_definitions(vec![definition(source)]),
        executor,
        workspace().into(),
        transcripts.path().into(),
        RuntimeIdentity::default(),
        max_parallel,
    );
    (controller, transcripts)
}

#[tokio::test(start_paused = true)]
async fn concurrent_cancels_of_one_run_both_return() {
    let started = Arc::new(Notify::new());
    let (controller, _dir) = controller_for(
        Arc::new(Store::open_in_memory()),
        ONE_STEP,
        Arc::new(BlockingExecutor {
            started: Arc::clone(&started),
        }),
        1,
    );
    let run = controller.start("flow", "").await.expect("start");
    started.notified().await;

    let (first, second) = tokio::time::timeout(LIMIT, async {
        tokio::join!(controller.cancel(&run.id), controller.cancel(&run.id))
    })
    .await
    .expect("both cancels return");
    // The store rejects the cancel of an already canceled run, so one call
    // may report that conflict; the other records the cancellation.
    assert!(first.is_ok() || second.is_ok(), "{first:?} {second:?}");
    assert_eq!(
        controller.get(&run.id).expect("get").status,
        RunStatus::Canceled
    );
}

#[tokio::test(start_paused = true)]
async fn cancel_concurrent_with_close_both_return() {
    let started = Arc::new(Notify::new());
    let (controller, _dir) = controller_for(
        Arc::new(Store::open_in_memory()),
        ONE_STEP,
        Arc::new(BlockingExecutor {
            started: Arc::clone(&started),
        }),
        1,
    );
    let run = controller.start("flow", "").await.expect("start");
    started.notified().await;

    let (canceled, ()) = tokio::time::timeout(LIMIT, async {
        tokio::join!(controller.cancel(&run.id), controller.close())
    })
    .await
    .expect("cancel and close return");
    canceled.expect("cancel");
    assert_eq!(controller.active_runs(), 0);
}

#[tokio::test(start_paused = true)]
async fn wait_follows_a_relaunch_until_the_run_settles() {
    let store = Arc::new(Store::open_in_memory());
    let (controller, _dir) =
        controller_for(Arc::clone(&store), ONE_STEP, Arc::new(FakeExecutor), 1);
    // A run that stays `running` with a ready step, as when a driver ended
    // just before a new launch was requested.
    store
        .create_run("run-1", &definition(ONE_STEP), workspace(), "", "", "", "")
        .expect("create");
    let active = |controller: &Controller| {
        let (finished, done) = watch::channel(DriverPhase::Driving);
        controller.active.lock().unwrap().insert(
            "run-1".to_string(),
            ActiveRun {
                cancel: CancellationToken::new(),
                done,
                relaunch_requested: false,
            },
        );
        finished
    };
    let first = active(&controller);

    let waiter = Arc::clone(&controller);
    let mut wait = Box::pin(async move { waiter.wait("run-1").await });
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut wait)
            .await
            .is_err()
    );

    // The first driver relaunches (inserting the new entry), then finishes.
    controller.active.lock().unwrap().remove("run-1");
    let second = active(&controller);
    first.send_replace(DriverPhase::Finished);
    assert!(
        tokio::time::timeout(Duration::from_secs(1), &mut wait)
            .await
            .is_err(),
        "wait returned while the relaunched driver still owned the run"
    );

    controller.active.lock().unwrap().remove("run-1");
    second.send_replace(DriverPhase::Finished);
    let run = tokio::time::timeout(LIMIT, &mut wait)
        .await
        .expect("wait returns")
        .expect("run");
    assert_eq!(run.status, RunStatus::Running);
}

struct ConflictingFinishExecutor {
    store: Arc<Store>,
    sibling_stopped: Arc<AtomicBool>,
    sibling_started: Arc<Notify>,
}

#[async_trait::async_trait]
impl Executor for ConflictingFinishExecutor {
    async fn execute(&self, attempt: Attempt, control: &Control) -> Result<String, String> {
        if attempt.step_id == "sibling" {
            self.sibling_started.notify_one();
            control.cancellation_token().cancelled().await;
            // Cleanup that needs the task to be polled after the stop signal.
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            self.sibling_stopped.store(true, Ordering::SeqCst);
            return Err("stopped".into());
        }
        self.sibling_started.notified().await;
        // The attempt is interrupted behind the driver's back, so recording
        // its result fails with a conflict.
        self.store
            .interrupt_attempt(&attempt.run_id, &attempt.step_id, attempt.attempt, "x")
            .expect("interrupt");
        Ok("late".into())
    }
}

#[tokio::test(start_paused = true)]
async fn a_store_error_in_a_batch_awaits_the_running_sibling() {
    let store = Arc::new(Store::open_in_memory());
    let stopped = Arc::new(AtomicBool::new(false));
    let (controller, _dir) = controller_for(
        Arc::clone(&store),
        br#"
version = 1
[[steps]]
id = "conflict"
agent = "worker"
prompt = "a"
[[steps]]
id = "sibling"
agent = "worker"
prompt = "b"
"#,
        Arc::new(ConflictingFinishExecutor {
            store: Arc::clone(&store),
            sibling_stopped: Arc::clone(&stopped),
            sibling_started: Arc::new(Notify::new()),
        }),
        2,
    );
    let run = controller.start("flow", "").await.expect("start");
    let settled = tokio::time::timeout(LIMIT, controller.wait(&run.id))
        .await
        .expect("wait returns")
        .expect("run");
    assert!(
        stopped.load(Ordering::SeqCst),
        "the driver returned before the sibling finished its cleanup"
    );
    assert_eq!(settled.status, RunStatus::Paused);
    assert_eq!(controller.active_runs(), 0);
}

#[tokio::test]
async fn an_oversize_prompt_and_input_is_rejected_before_the_run_is_stored() {
    let store = Arc::new(Store::open_in_memory());
    let source = format!(
        "version = 1\n[[steps]]\nid = \"only\"\nagent = \"worker\"\nprompt = \"{}\"\n",
        "p".repeat(40 << 10)
    );
    let (controller, _dir) = controller_for(
        Arc::clone(&store),
        source.as_bytes(),
        Arc::new(FakeExecutor),
        1,
    );
    let input = "i".repeat(30 << 10);

    let error = controller
        .start("flow", &input)
        .await
        .expect_err("oversize start");
    assert!(error.to_string().contains("65536"), "{error}");
    assert!(controller.list().expect("list").is_empty());

    // A run stored before the check existed is rejected at fork as well.
    store
        .create_run(
            "run-1",
            &definition(source.as_bytes()),
            workspace(),
            "",
            "",
            "",
            &input,
        )
        .expect("create");
    controller
        .fork("run-1", "only")
        .await
        .expect_err("oversize fork");
    assert_eq!(controller.list().expect("list").len(), 1);
}

#[tokio::test(start_paused = true)]
async fn cancel_returns_while_the_driver_waits_for_a_permit() {
    let started = Arc::new(Notify::new());
    let (controller, _dir) = controller_for(
        Arc::new(Store::open_in_memory()),
        ONE_STEP,
        Arc::new(BlockingExecutor {
            started: Arc::clone(&started),
        }),
        1,
    );
    let holder = controller.start("flow", "").await.expect("start holder");
    started.notified().await;
    let waiting = controller.start("flow", "").await.expect("start waiting");
    // Paused time advances only when every task is idle, so the second
    // driver has reached the semaphore after this sleep.
    tokio::time::sleep(Duration::from_millis(1)).await;

    let canceled = tokio::time::timeout(LIMIT, controller.cancel(&waiting.id))
        .await
        .expect("cancel returns without a free permit")
        .expect("cancel");
    assert_eq!(canceled.status, RunStatus::Canceled);
    assert_eq!(canceled.steps[0].status, StepStatus::Canceled);

    controller.cancel(&holder.id).await.expect("cancel holder");
}

/// A driver task that ended without removing its entry (a panic drops the
/// sender) must not keep `wait` or `cancel` looping over the same entry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiters_return_when_a_driver_ended_without_removing_its_entry() {
    let store = Arc::new(Store::open_in_memory());
    let (controller, _dir) =
        controller_for(Arc::clone(&store), ONE_STEP, Arc::new(FakeExecutor), 1);
    store
        .create_run("run-1", &definition(ONE_STEP), workspace(), "", "", "", "")
        .expect("create");
    let orphan = |controller: &Controller| {
        let (finished, done) = watch::channel(DriverPhase::Driving);
        controller.active.lock().unwrap().insert(
            "run-1".to_string(),
            ActiveRun {
                cancel: CancellationToken::new(),
                done,
                relaunch_requested: false,
            },
        );
        drop(finished);
    };

    orphan(&controller);
    let waiter = Arc::clone(&controller);
    let wait = tokio::spawn(async move { waiter.wait("run-1").await });
    let run = tokio::time::timeout(Duration::from_secs(5), wait)
        .await
        .expect("wait returns")
        .expect("join")
        .expect("run");
    assert_eq!(run.status, RunStatus::Running);
    assert!(!controller.active.lock().unwrap().contains_key("run-1"));

    orphan(&controller);
    let canceler = Arc::clone(&controller);
    let cancel = tokio::spawn(async move { canceler.cancel("run-1").await });
    let run = tokio::time::timeout(Duration::from_secs(5), cancel)
        .await
        .expect("cancel returns")
        .expect("join")
        .expect("cancel");
    assert_eq!(run.status, RunStatus::Canceled);
}
