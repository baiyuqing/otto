//! Store transactions for gate requests, answers, rejection with attempts in
//! flight and forks of forks.

use super::*;

/// `a` and the gate `g` are ready at once; `d` needs the gate.
pub(super) const ROOT_AND_GATE: &[u8] = br#"version = 1
[[steps]]
id = "a"
agent = "worker"
prompt = "a"
[[steps]]
id = "g"
kind = "approval"
prompt = "approve?"
[[steps]]
id = "d"
agent = "worker"
prompt = "d"
needs = ["g"]
"#;

fn status(store: &Store, run: &str) -> RunStatus {
    store.get_run(run).expect("get").expect("run").status
}

fn kinds(store: &Store, run: &str) -> Vec<String> {
    store
        .events(run, 0)
        .expect("events")
        .into_iter()
        .map(|event| event.kind)
        .collect()
}

/// A run of ROOT_AND_GATE whose gate waits and whose `a` failed.
fn failed_with_a_canceled_gate(store: &Store) {
    store
        .create_run(
            "run-1",
            &definition(ROOT_AND_GATE),
            "/w",
            "p",
            "provider",
            "m",
            "",
        )
        .expect("create");
    store.request_approval("req-1", "run-1", "g").expect("gate");
    let attempt = store
        .claim_ready("run-1", "a", "/tmp/a1.jsonl")
        .expect("claim a");
    store
        .finish_attempt("run-1", "a", attempt, Err("boom"))
        .expect("fail a");
}

#[test]
fn a_failure_cancels_the_pending_gate_request() {
    let store = Store::open_in_memory();
    failed_with_a_canceled_gate(&store);
    let run = store.get_run("run-1").expect("get").expect("run");
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.steps[1].status, StepStatus::Canceled);
    let requests = store.requests("run-1").expect("requests");
    assert_eq!(requests[0].status, "canceled");
}

#[test]
fn rejecting_a_stale_gate_keeps_the_run_failed() {
    let store = Store::open_in_memory();
    failed_with_a_canceled_gate(&store);
    let events = kinds(&store, "run-1").len();

    let error = store.respond("req-1", false).expect_err("stale reject");
    assert!(matches!(error, Error::Conflict(_)), "{error:?}");
    assert_eq!(status(&store, "run-1"), RunStatus::Failed);
    assert_eq!(
        kinds(&store, "run-1").len(),
        events,
        "a refused answer wrote events"
    );
    store
        .retry("run-1", "a")
        .expect("the failed step stays retryable");
}

#[test]
fn approving_a_stale_gate_records_no_success() {
    let store = Store::open_in_memory();
    failed_with_a_canceled_gate(&store);

    store.respond("req-1", true).expect_err("stale approve");
    let run = store.get_run("run-1").expect("get").expect("run");
    assert_eq!(run.steps[1].status, StepStatus::Canceled);
    assert!(
        !kinds(&store, "run-1")
            .iter()
            .any(|kind| kind == "approval_approved")
    );
    assert_eq!(
        store
            .fork_run("fork-1", "run-1", "g")
            .expect_err("fork after the canceled gate")
            .message(),
        "workflow fork boundary is not a committed success"
    );
}

#[test]
fn an_answer_needs_a_waiting_step_and_a_live_run() {
    let store = Store::open_in_memory();
    store
        .create_run(
            "run-1",
            &definition(ROOT_AND_GATE),
            "/w",
            "p",
            "provider",
            "m",
            "",
        )
        .expect("create");
    store.request_approval("req-1", "run-1", "g").expect("gate");
    store.cancel_run("run-1").expect("cancel");
    // `cancel_run` canceled the request with its step.
    let error = store
        .respond("req-1", true)
        .expect_err("answer after cancel");
    assert_eq!(
        error.message(),
        "approval request was canceled because its step no longer waits"
    );
    assert_eq!(status(&store, "run-1"), RunStatus::Canceled);
}

/// A gate requested after a failure, while a retried sibling runs, is
/// canceled when the run becomes `failed`, so no pending request outlives
/// its run.
#[test]
fn a_run_that_becomes_failed_cancels_its_waiting_gate() {
    let store = Store::open_in_memory();
    let definition = definition(
        br#"version = 1
[[steps]]
id = "a"
agent = "worker"
prompt = "a"
[[steps]]
id = "b"
agent = "worker"
prompt = "b"
[[steps]]
id = "g"
kind = "approval"
prompt = "approve?"
"#,
    );
    store
        .create_run("run-1", &definition, "/w", "p", "provider", "m", "")
        .expect("create");
    store.claim_ready("run-1", "a", "/tmp/a").expect("claim a");
    store.claim_ready("run-1", "b", "/tmp/b").expect("claim b");
    store
        .finish_attempt("run-1", "a", 1, Err("boom"))
        .expect("fail a");
    store.recover("/w").expect("recover");
    // Retrying `b` revives the gate that the failure canceled.
    store.retry("run-1", "b").expect("retry b");
    store.request_approval("req-1", "run-1", "g").expect("gate");
    let attempt = store.claim_ready("run-1", "b", "/tmp/b2").expect("claim b");
    let transition = store
        .finish_attempt("run-1", "b", attempt, Ok("b done"))
        .expect("finish b");

    assert_eq!(transition.after, RunStatus::Failed);
    assert!(transition.ended());
    let run = store.get_run("run-1").expect("get").expect("run");
    assert_eq!(run.steps[2].status, StepStatus::Canceled);
    assert_eq!(
        store.requests("run-1").expect("requests")[0].status,
        "canceled"
    );
}

#[test]
fn a_rejection_with_a_running_sibling_is_canceling_until_the_attempt_ends() {
    let store = Store::open_in_memory();
    store
        .create_run(
            "run-1",
            &definition(ROOT_AND_GATE),
            "/w",
            "p",
            "provider",
            "m",
            "",
        )
        .expect("create");
    store.request_approval("req-1", "run-1", "g").expect("gate");
    let attempt = store.claim_ready("run-1", "a", "/tmp/a").expect("claim a");

    let GateAnswer::Recorded { transition, .. } = store.respond("req-1", false).expect("reject")
    else {
        panic!("the rejection was not recorded");
    };
    assert_eq!(transition.after, RunStatus::Canceling);
    assert!(!transition.ended());
    let run = store.get_run("run-1").expect("get").expect("run");
    assert_eq!(run.status, RunStatus::Canceling);
    assert_eq!(run.steps[0].status, StepStatus::Running);
    assert_eq!(run.steps[1].status, StepStatus::Canceled);
    assert_eq!(run.steps[2].status, StepStatus::Canceled);
    // A canceling run takes no other answer, retry or resume.
    store
        .retry("run-1", "a")
        .expect_err("retry while canceling");
    store.resume("run-1").expect("resume leaves it unchanged");
    assert_eq!(status(&store, "run-1"), RunStatus::Canceling);

    let transition = store
        .cancel_attempt("run-1", "a", attempt)
        .expect("record the stopped attempt");
    assert_eq!(transition.after, RunStatus::Canceled);
    assert!(transition.ended());
    let run = store.get_run("run-1").expect("get").expect("run");
    assert_eq!(run.steps[0].status, StepStatus::Canceled);
    let kinds = kinds(&store, "run-1");
    let position = |kind: &str| kinds.iter().position(|k| k == kind).expect(kind);
    assert!(position("approval_rejected") < position("run_canceling"));
    assert!(position("run_canceling") < position("step_canceled"));
    assert!(position("step_canceled") < position("run_canceled"));
    assert_eq!(kinds.iter().filter(|k| *k == "run_canceled").count(), 1);
}

#[test]
fn an_attempt_that_finishes_during_canceling_ends_the_run_canceled() {
    let store = Store::open_in_memory();
    store
        .create_run(
            "run-1",
            &definition(ROOT_AND_GATE),
            "/w",
            "p",
            "provider",
            "m",
            "",
        )
        .expect("create");
    store.request_approval("req-1", "run-1", "g").expect("gate");
    let attempt = store.claim_ready("run-1", "a", "/tmp/a").expect("claim a");
    store.respond("req-1", false).expect("reject");

    let transition = store
        .finish_attempt("run-1", "a", attempt, Ok("late"))
        .expect("finish a");
    assert_eq!(transition.after, RunStatus::Canceled);
    // Nothing the rejection canceled becomes ready.
    let run = store.get_run("run-1").expect("get").expect("run");
    assert_eq!(run.steps[2].status, StepStatus::Canceled);
}

#[test]
fn a_rejection_without_running_attempts_cancels_the_run_at_once() {
    let store = Store::open_in_memory();
    store
        .create_run(
            "run-1",
            &definition(ROOT_AND_GATE),
            "/w",
            "p",
            "provider",
            "m",
            "",
        )
        .expect("create");
    store.request_approval("req-1", "run-1", "g").expect("gate");

    let GateAnswer::Recorded { transition, .. } = store.respond("req-1", false).expect("reject")
    else {
        panic!("the rejection was not recorded");
    };
    assert_eq!(transition.after, RunStatus::Canceled);
    assert!(transition.ended());
    assert!(!kinds(&store, "run-1").iter().any(|k| k == "run_canceling"));
    assert_eq!(
        store.respond("req-1", false).expect("repeat"),
        GateAnswer::Repeated {
            run_id: "run-1".into()
        }
    );
}

#[test]
fn recovery_of_a_canceling_run_records_its_attempt_canceled() {
    let store = Store::open_in_memory();
    store
        .create_run(
            "run-1",
            &definition(ROOT_AND_GATE),
            "/w",
            "p",
            "provider",
            "m",
            "",
        )
        .expect("create");
    store.request_approval("req-1", "run-1", "g").expect("gate");
    store.claim_ready("run-1", "a", "/tmp/a").expect("claim a");
    store.respond("req-1", false).expect("reject");

    // Process death here: the attempt never reported its end.
    assert_eq!(store.recover("/w").expect("recover"), 1);
    let run = store.get_run("run-1").expect("get").expect("run");
    assert_eq!(run.status, RunStatus::Canceled);
    assert_eq!(run.steps[0].status, StepStatus::Canceled);
    let kinds = kinds(&store, "run-1");
    assert!(!kinds.iter().any(|k| k == "step_interrupted"), "{kinds:?}");
    assert_eq!(store.recover("/w").expect("recover again"), 0);
}

#[test]
fn recording_an_attempt_that_is_not_running_writes_nothing() {
    let store = Store::open_in_memory();
    store
        .create_run(
            "run-1",
            &definition(TWO_STEP),
            "/w",
            "p",
            "provider",
            "m",
            "",
        )
        .expect("create");
    let attempt = store.claim_ready("run-1", "a", "/tmp/a").expect("claim a");
    store
        .finish_attempt("run-1", "a", attempt, Ok("done"))
        .expect("finish a");
    let events = kinds(&store, "run-1").len();

    store
        .cancel_attempt("run-1", "a", attempt)
        .expect_err("cancel a finished attempt");
    store
        .interrupt_attempt("run-1", "a", attempt, "late")
        .expect_err("interrupt a finished attempt");
    store
        .finish_attempt("run-1", "a", attempt, Err("late"))
        .expect_err("finish twice");
    assert_eq!(kinds(&store, "run-1").len(), events);
    assert_eq!(
        store.get_run("run-1").expect("get").expect("run").steps[0].status,
        StepStatus::Succeeded
    );
}

#[test]
fn a_fork_of_a_fork_references_the_run_that_owns_each_attempt() {
    let store = Store::open_in_memory();
    let definition = definition(
        br#"version = 1
[[steps]]
id = "first"
agent = "worker"
prompt = "first"
[[steps]]
id = "second"
agent = "worker"
prompt = "second"
needs = ["first"]
[[steps]]
id = "third"
agent = "worker"
prompt = "third"
needs = ["second"]
"#,
    );
    store
        .create_run("run-1", &definition, "/w", "p", "provider", "m", "")
        .expect("create");
    let attempt = store
        .claim_ready("run-1", "first", "/tmp/f")
        .expect("claim");
    store
        .finish_attempt("run-1", "first", attempt, Ok("first done"))
        .expect("finish");
    store
        .fork_run("fork-1", "run-1", "first")
        .expect("first fork");
    let attempt = store
        .claim_ready("fork-1", "second", "/tmp/s")
        .expect("claim in the fork");
    store
        .finish_attempt("fork-1", "second", attempt, Ok("second done"))
        .expect("finish in the fork");

    let fork = store
        .fork_run("fork-2", "fork-1", "second")
        .expect("fork of the fork");

    assert_eq!(fork.forked_from_run_id.as_deref(), Some("fork-1"));
    let first = &fork.steps[0];
    assert_eq!(first.status, StepStatus::Succeeded);
    assert_eq!(first.result, "first done");
    assert_eq!(first.source_run_id.as_deref(), Some("run-1"));
    assert_eq!(first.source_step_id.as_deref(), Some("first"));
    assert_eq!(first.source_attempt, Some(1));
    let second = &fork.steps[1];
    assert_eq!(second.source_run_id.as_deref(), Some("fork-1"));
    assert_eq!(second.source_step_id.as_deref(), Some("second"));
    assert_eq!(second.source_attempt, Some(1));
    assert_eq!(fork.steps[2].status, StepStatus::Ready);
}
