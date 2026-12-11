//! Resume without a retried step: which runs it admits and which it rejects.

use super::*;

fn counting_controller(
    store: Arc<Store>,
    definition: Definition,
) -> (Arc<Controller>, Arc<AtomicUsize>, tempfile::TempDir) {
    let calls = Arc::new(AtomicUsize::new(0));
    let transcripts = tempfile::tempdir().expect("transcripts");
    let controller = Controller::new(
        store,
        Catalog::from_definitions(vec![definition]),
        Arc::new(CountingExecutor(Arc::clone(&calls))),
        workspace().into(),
        transcripts.path().into(),
        RuntimeIdentity::default(),
        1,
    );
    (controller, calls, transcripts)
}

#[tokio::test]
async fn resume_admits_the_ready_steps_of_a_paused_run() {
    let store = Arc::new(Store::open_in_memory());
    let definition = definition(TWO_STEP);
    store
        .create_run("run-1", &definition, workspace(), "", "", "", "")
        .expect("create");
    let attempt = store
        .claim_ready("run-1", "a", "/tmp/a1.jsonl")
        .expect("claim a");
    store
        .finish_attempt("run-1", "a", attempt, Ok("a done"))
        .expect("finish a");
    // Process death while `b` waited for a permit: no step was interrupted.
    store.recover(workspace()).expect("recover");
    assert_eq!(
        store.get_run("run-1").expect("get").expect("run").status,
        RunStatus::Paused
    );
    let (controller, calls, _transcripts) = counting_controller(store, definition);

    let resumed = controller.resume("run-1", None).await.expect("resume");
    assert_eq!(resumed.status, RunStatus::Running);
    let done = controller.wait("run-1").await.expect("wait");
    assert_eq!(done.status, RunStatus::Succeeded, "{:?}", done.steps);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn resume_rejects_a_paused_run_with_an_interrupted_step() {
    let store = Arc::new(Store::open_in_memory());
    let definition = definition(TWO_STEP);
    store
        .create_run("run-1", &definition, workspace(), "", "", "", "")
        .expect("create");
    store
        .claim_ready("run-1", "a", "/tmp/a1.jsonl")
        .expect("claim a");
    store.recover(workspace()).expect("recover");
    let (controller, calls, _transcripts) = counting_controller(store, definition);

    let error = controller
        .resume("run-1", None)
        .await
        .expect_err("an interrupted step needs a retry");
    assert_eq!(
        error.message(),
        "workflow run has a failed or interrupted step; select that step for retry"
    );
    assert_eq!(
        controller.get("run-1").expect("run").status,
        RunStatus::Paused
    );
    assert_eq!(controller.active_runs(), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn resume_rejects_a_failed_run() {
    let store = Arc::new(Store::open_in_memory());
    let definition = definition(TWO_STEP);
    store
        .create_run("run-1", &definition, workspace(), "", "", "", "")
        .expect("create");
    let attempt = store
        .claim_ready("run-1", "a", "/tmp/a1.jsonl")
        .expect("claim a");
    store
        .finish_attempt("run-1", "a", attempt, Err("boom"))
        .expect("fail a");
    let (controller, calls, _transcripts) = counting_controller(store, definition);

    let error = controller
        .resume("run-1", None)
        .await
        .expect_err("a failed run needs a retry");
    assert_eq!(
        error.message(),
        "workflow run failed; select a failed step for retry"
    );
    assert_eq!(
        controller.get("run-1").expect("run").status,
        RunStatus::Failed
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_gate_approved_while_paused_runs_its_dependent_after_resume() {
    let store = Arc::new(Store::open_in_memory());
    let definition = definition(
        br#"version = 1
[[steps]]
id = "a"
agent = "worker"
prompt = "a"
[[steps]]
id = "gate"
kind = "approval"
prompt = "approve?"
[[steps]]
id = "after"
agent = "worker"
prompt = "after"
needs = ["gate"]
"#,
    );
    store
        .create_run("run-1", &definition, workspace(), "", "", "", "")
        .expect("create");
    store
        .request_approval("request-1", "run-1", "gate")
        .expect("request");
    // A driver error before `a` was claimed.
    store.pause_run("run-1", "driver error").expect("pause");
    assert_eq!(
        store.get_run("run-1").expect("get").expect("run").status,
        RunStatus::Paused
    );
    let (controller, calls, _transcripts) = counting_controller(store, definition);

    let approved = controller
        .respond("request-1", true)
        .await
        .expect("approve while paused");
    assert_eq!(approved.status, RunStatus::Paused, "{:?}", approved.steps);
    assert_eq!(approved.steps[1].status, StepStatus::Succeeded);
    assert_eq!(approved.steps[2].status, StepStatus::Pending);
    assert_eq!(
        controller.active_runs(),
        0,
        "an answer resumed a paused run"
    );

    let resumed = controller.resume("run-1", None).await.expect("resume");
    assert_eq!(resumed.status, RunStatus::Running);
    assert_eq!(resumed.steps[2].status, StepStatus::Ready);
    let done = controller.wait("run-1").await.expect("wait");
    assert_eq!(done.status, RunStatus::Succeeded, "{:?}", done.steps);
    assert_eq!(done.steps[2].result, "after done");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
