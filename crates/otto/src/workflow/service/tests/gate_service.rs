//! The controller and the approval service: gates that follow their steps,
//! startup reconciliation, rejection and cancel with attempts in flight, and
//! apply failures.

use super::gates::ROOT_AND_GATE;
use super::*;
use crate::approval::Service;
use otto_core::approval::State;

fn controller_for(
    store: Arc<Store>,
    source: &[u8],
    executor: Arc<dyn Executor>,
) -> (Arc<Controller>, tempfile::TempDir) {
    let transcripts = tempfile::tempdir().expect("transcripts");
    let controller = Controller::new(
        store,
        Catalog::from_definitions(vec![definition(source)]),
        executor,
        workspace().into(),
        transcripts.path().into(),
        RuntimeIdentity::default(),
        2,
    );
    (controller, transcripts)
}

/// The last recorded state of the approval-service request published for
/// the workflow request `id`, read from the change journal so that reading
/// it changes nothing.
fn published_state(approvals: &Service, id: &str) -> Option<State> {
    approvals
        .events(workspace(), None, 0)
        .expect("approval events")
        .into_iter()
        .filter(|change| change.request.subject.source == "workflow")
        .filter(|change| change.request.subject.id == id)
        .map(|change| change.request.state)
        .next_back()
}

/// Waits for `ready`, yielding to the driver task in between.
async fn until(mut ready: impl FnMut() -> bool) {
    for _ in 0..2000 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("condition not reached");
}

struct FailExecutor;

#[async_trait::async_trait]
impl Executor for FailExecutor {
    async fn execute(&self, _attempt: Attempt, _control: &Control) -> Result<String, String> {
        Err("boom".into())
    }
}

#[tokio::test]
async fn a_sibling_failure_supersedes_the_published_gate() {
    let store = Arc::new(Store::open_in_memory());
    let (controller, _dir) =
        controller_for(Arc::clone(&store), ROOT_AND_GATE, Arc::new(FailExecutor));
    let approvals = Arc::new(Service::in_memory().expect("approvals"));
    controller.attach_approvals(&approvals).expect("attach");

    let run = controller.start("flow", "").await.expect("start");
    let failed = controller.wait(&run.id).await.expect("wait");
    assert_eq!(failed.status, RunStatus::Failed);
    let request = controller
        .requests(&run.id)
        .expect("requests")
        .pop()
        .expect("request");
    assert_eq!(request.status, "canceled");
    assert_eq!(
        published_state(&approvals, &request.id),
        Some(State::Superseded)
    );
    assert!(
        approvals
            .snapshot(workspace(), None)
            .expect("snapshot")
            .requests
            .is_empty()
    );
}

#[tokio::test]
async fn startup_reconciliation_supersedes_stale_gates_and_publishes_live_ones() {
    let store = Arc::new(Store::open_in_memory());
    let approvals = Arc::new(Service::in_memory().expect("approvals"));
    // An earlier process published the gate of run-1, and a failure canceled
    // the gate request before that process withdrew the published one.
    store
        .create_run(
            "run-1",
            &definition(ROOT_AND_GATE),
            workspace(),
            "",
            "",
            "",
            "",
        )
        .expect("create");
    let stale = store.request_approval("req-1", "run-1", "g").expect("gate");
    crate::workflow::approval::publish(&approvals, workspace(), &stale).expect("publish");
    let attempt = store.claim_ready("run-1", "a", "/tmp/a").expect("claim");
    store
        .finish_attempt("run-1", "a", attempt, Err("boom"))
        .expect("fail");
    // run-2 waits for its gate, which no approval service has seen yet.
    store
        .create_run(
            "run-2",
            &definition(ROOT_AND_GATE),
            workspace(),
            "",
            "",
            "",
            "",
        )
        .expect("create");
    store.request_approval("req-2", "run-2", "g").expect("gate");
    assert_eq!(published_state(&approvals, "req-1"), Some(State::Pending));

    let (controller, _dir) =
        controller_for(Arc::clone(&store), ROOT_AND_GATE, Arc::new(FakeExecutor));
    controller.attach_approvals(&approvals).expect("attach");

    assert_eq!(
        published_state(&approvals, "req-1"),
        Some(State::Superseded)
    );
    assert_eq!(published_state(&approvals, "req-2"), Some(State::Pending));
}

/// Blocks `a` until the run's cancellation reaches it, then until `release`.
struct HeldExecutor {
    started: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    release: CancellationToken,
}

#[async_trait::async_trait]
impl Executor for HeldExecutor {
    async fn execute(&self, _attempt: Attempt, control: &Control) -> Result<String, String> {
        self.started.store(true, Ordering::SeqCst);
        control.cancellation_token().cancelled().await;
        self.stopped.store(true, Ordering::SeqCst);
        self.release.cancelled().await;
        Err("context canceled".into())
    }
}

fn held() -> (
    HeldExecutor,
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    CancellationToken,
) {
    let started = Arc::new(AtomicBool::new(false));
    let stopped = Arc::new(AtomicBool::new(false));
    let release = CancellationToken::new();
    let executor = HeldExecutor {
        started: Arc::clone(&started),
        stopped: Arc::clone(&stopped),
        release: release.clone(),
    };
    (executor, started, stopped, release)
}

#[tokio::test]
async fn a_rejection_is_canceling_until_the_running_sibling_stops() {
    let store = Arc::new(Store::open_in_memory());
    let (executor, started, stopped, release) = held();
    let (controller, _dir) = controller_for(Arc::clone(&store), ROOT_AND_GATE, Arc::new(executor));
    let run = controller.start("flow", "").await.expect("start");
    until(|| {
        started.load(Ordering::SeqCst)
            && controller
                .requests(&run.id)
                .is_ok_and(|requests| requests.len() == 1)
    })
    .await;
    let request = controller
        .requests(&run.id)
        .expect("requests")
        .pop()
        .expect("request");

    let rejected = controller
        .respond(&request.id, false)
        .await
        .expect("reject");
    assert_eq!(rejected.status, RunStatus::Canceling);
    assert_eq!(rejected.steps[0].status, StepStatus::Running);
    assert_eq!(rejected.steps[2].status, StepStatus::Canceled);
    // The rejection reached the attempt, which has not ended yet.
    until(|| stopped.load(Ordering::SeqCst)).await;
    assert_eq!(
        controller.get(&run.id).expect("run").status,
        RunStatus::Canceling
    );

    release.cancel();
    let canceled = controller.wait(&run.id).await.expect("wait");
    assert_eq!(canceled.status, RunStatus::Canceled);
    assert_eq!(canceled.steps[0].status, StepStatus::Canceled);
    assert_eq!(controller.active_runs(), 0, "a canceled run was relaunched");
}

#[tokio::test]
async fn cancel_records_canceling_and_returns_after_the_attempt_stopped() {
    let store = Arc::new(Store::open_in_memory());
    let (executor, started, stopped, release) = held();
    let (controller, _dir) = controller_for(Arc::clone(&store), TWO_STEP, Arc::new(executor));
    let run = controller.start("flow", "").await.expect("start");
    until(|| started.load(Ordering::SeqCst)).await;

    let canceler = Arc::clone(&controller);
    let id = run.id.clone();
    let cancel = tokio::spawn(async move { canceler.cancel(&id).await });
    until(|| stopped.load(Ordering::SeqCst)).await;
    assert_eq!(
        controller.get(&run.id).expect("run").status,
        RunStatus::Canceling
    );
    assert!(!cancel.is_finished());

    release.cancel();
    let canceled = cancel.await.expect("join").expect("cancel");
    assert_eq!(canceled.status, RunStatus::Canceled);
    assert!(
        canceled
            .steps
            .iter()
            .all(|step| step.status == StepStatus::Canceled)
    );
}

#[tokio::test]
async fn a_crash_while_canceling_recovers_the_run_as_canceled() {
    let store = Arc::new(Store::open_in_memory());
    let (executor, started, _stopped, _release) = held();
    let (controller, _dir) = controller_for(Arc::clone(&store), ROOT_AND_GATE, Arc::new(executor));
    let run = controller.start("flow", "").await.expect("start");
    until(|| {
        started.load(Ordering::SeqCst)
            && controller
                .requests(&run.id)
                .is_ok_and(|requests| requests.len() == 1)
    })
    .await;
    let request = controller
        .requests(&run.id)
        .expect("requests")
        .pop()
        .expect("request");
    controller
        .respond(&request.id, false)
        .await
        .expect("reject");

    // The process dies while the attempt is still held: recovery by the next
    // process sees the stored state only.
    assert_eq!(store.recover(workspace()).expect("recover"), 1);
    let recovered = store.get_run(&run.id).expect("get").expect("run");
    assert_eq!(recovered.status, RunStatus::Canceled);
    assert_eq!(recovered.steps[0].status, StepStatus::Canceled);
}

/// A workflow domain whose application always fails.
struct FailingDomain;

impl crate::approval::Domain for FailingDomain {
    fn details(&self, _request: &otto_core::approval::Request) -> crate::approval::Result<String> {
        Ok("approve?".into())
    }
    fn apply(&self, _request: &otto_core::approval::Request) -> crate::approval::Result<()> {
        Err(crate::approval::Error::Unavailable)
    }
}

#[tokio::test]
async fn respond_reports_a_decision_that_the_gate_did_not_record() {
    let store = Arc::new(Store::open_in_memory());
    let gate_only = br#"version = 1
[[steps]]
id = "g"
kind = "approval"
prompt = "approve?"
"#;
    let (controller, _dir) = controller_for(Arc::clone(&store), gate_only, Arc::new(FakeExecutor));
    let approvals = Arc::new(Service::in_memory().expect("approvals"));
    controller.attach_approvals(&approvals).expect("attach");
    let run = controller.start("flow", "").await.expect("start");
    assert_eq!(
        controller.wait(&run.id).await.expect("wait").status,
        RunStatus::Waiting
    );
    let request = controller
        .requests(&run.id)
        .expect("requests")
        .pop()
        .expect("request");
    approvals
        .register_domain(workspace(), "workflow", Arc::new(FailingDomain))
        .expect("replace the domain");

    let error = controller
        .respond(&request.id, true)
        .await
        .expect_err("the gate did not record the approval");
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert!(error.message().contains("application Failed"), "{error}");
    assert_eq!(
        controller.get(&run.id).expect("run").status,
        RunStatus::Waiting
    );
    assert_eq!(
        controller.requests(&run.id).expect("requests")[0].status,
        "pending"
    );
}

#[tokio::test]
async fn respond_records_a_human_approval_through_the_approval_service() {
    let store = Arc::new(Store::open_in_memory());
    let (controller, _dir) =
        controller_for(Arc::clone(&store), ROOT_AND_GATE, Arc::new(FakeExecutor));
    let approvals = Arc::new(Service::in_memory().expect("approvals"));
    controller.attach_approvals(&approvals).expect("attach");
    let run = controller.start("flow", "").await.expect("start");
    assert_eq!(
        controller.wait(&run.id).await.expect("wait").status,
        RunStatus::Waiting
    );
    let request = controller
        .requests(&run.id)
        .expect("requests")
        .pop()
        .expect("request");

    let approved = controller
        .respond(&request.id, true)
        .await
        .expect("approve");
    assert_ne!(approved.status, RunStatus::Waiting);
    assert_eq!(
        controller.wait(&run.id).await.expect("wait").status,
        RunStatus::Succeeded
    );
    assert_eq!(
        published_state(&approvals, &request.id),
        Some(State::Approved)
    );
    // A repeated answer is accepted without a second decision.
    controller.respond(&request.id, true).await.expect("repeat");
    controller
        .respond(&request.id, false)
        .await
        .expect_err("a different answer");
}
