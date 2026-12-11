//! Table tests for the run settlement rules.

use super::contracts::{RunStatus, StepStatus};
use super::settlement::{Resume, RunOwner, StepCounts, cancellation, next_status, resume, settle};

use RunStatus::{Canceled, Canceling, Failed, Paused, Running, Succeeded, Waiting};

/// (status name, count) pairs; pending steps are named `pending_unblocked`
/// and `pending_blocked`.
type Entries = &'static [(&'static str, usize)];

/// Builds counts from (status name, count) pairs.
fn counts(entries: &[(&str, usize)]) -> StepCounts {
    let mut counts = StepCounts::default();
    for &(name, count) in entries {
        let slot = match name {
            "pending_unblocked" => &mut counts.pending_unblocked,
            "pending_blocked" => &mut counts.pending_blocked,
            "ready" => &mut counts.ready,
            "running" => &mut counts.running,
            "waiting" => &mut counts.waiting,
            "succeeded" => &mut counts.succeeded,
            "failed" => &mut counts.failed,
            "canceled" => &mut counts.canceled,
            "interrupted" => &mut counts.interrupted,
            other => panic!("unknown step status {other}"),
        };
        *slot = count;
    }
    counts
}

#[test]
fn next_status_follows_the_documented_rule_order() {
    // (step counts, status for RunOwner::Driver, status for RunOwner::None)
    let table: &[(Entries, RunStatus, RunStatus)] = &[
        // Rule 1: every step succeeded.
        (&[], Succeeded, Succeeded),
        (&[("succeeded", 3)], Succeeded, Succeeded),
        // Rule 2: an attempt in flight keeps the run running.
        (&[("running", 1), ("succeeded", 1)], Running, Running),
        (&[("running", 1), ("interrupted", 1)], Running, Running),
        (&[("running", 1), ("failed", 1)], Running, Running),
        (&[("running", 1), ("ready", 1)], Running, Running),
        (&[("running", 1), ("waiting", 1)], Running, Running),
        // Rule 3: an interrupted step pauses the run, whatever else remains.
        (&[("interrupted", 1)], Paused, Paused),
        (&[("interrupted", 1), ("failed", 1)], Paused, Paused),
        (&[("interrupted", 1), ("ready", 1)], Paused, Paused),
        (&[("interrupted", 1), ("waiting", 1)], Paused, Paused),
        (
            &[("interrupted", 1), ("pending_unblocked", 1)],
            Paused,
            Paused,
        ),
        (&[("interrupted", 1), ("canceled", 1)], Paused, Paused),
        // Rule 4: a ready step runs only when a driver claims it.
        (&[("ready", 1)], Running, Paused),
        (&[("ready", 1), ("succeeded", 1)], Running, Paused),
        (&[("ready", 1), ("failed", 1)], Running, Paused),
        (&[("ready", 1), ("waiting", 1)], Running, Paused),
        (&[("ready", 1), ("pending_unblocked", 1)], Running, Paused),
        (&[("ready", 1), ("pending_blocked", 1)], Running, Paused),
        // Rule 5: a failed step with nothing in flight or admitted.
        (&[("failed", 1)], Failed, Failed),
        (&[("failed", 1), ("waiting", 1)], Failed, Failed),
        (&[("failed", 1), ("canceled", 2)], Failed, Failed),
        (&[("failed", 1), ("pending_blocked", 1)], Failed, Failed),
        (&[("failed", 1), ("pending_unblocked", 1)], Failed, Failed),
        // Rule 6: a human gate.
        (&[("waiting", 1)], Waiting, Waiting),
        (&[("waiting", 1), ("pending_blocked", 1)], Waiting, Waiting),
        (
            &[("waiting", 1), ("pending_unblocked", 1)],
            Waiting,
            Waiting,
        ),
        (&[("waiting", 1), ("canceled", 1)], Waiting, Waiting),
        // Rule 7: a gate approved while the run was paused.
        (&[("pending_unblocked", 1)], Paused, Paused),
        (
            &[("pending_unblocked", 1), ("succeeded", 2)],
            Paused,
            Paused,
        ),
        (
            &[("pending_unblocked", 1), ("pending_blocked", 1)],
            Paused,
            Paused,
        ),
        (&[("pending_unblocked", 1), ("canceled", 1)], Paused, Paused),
        // Rule 8: nothing can advance the remaining steps.
        (&[("canceled", 1)], Canceled, Canceled),
        (&[("canceled", 1), ("succeeded", 1)], Canceled, Canceled),
        (
            &[("canceled", 1), ("pending_blocked", 1)],
            Canceled,
            Canceled,
        ),
    ];
    for (entries, driver, none) in table {
        let counts = counts(entries);
        assert_eq!(
            next_status(&counts, RunOwner::Driver),
            *driver,
            "Driver, {entries:?}"
        );
        assert_eq!(
            next_status(&counts, RunOwner::None),
            *none,
            "None, {entries:?}"
        );
    }
}

#[test]
fn step_counts_split_pending_steps_by_their_dependencies() {
    let step = |id: &str, status: StepStatus, needs: &[&str]| {
        (
            id.to_string(),
            status,
            needs.iter().map(|need| (*need).to_string()).collect(),
        )
    };
    let steps = vec![
        step("done", StepStatus::Succeeded, &[]),
        step("gone", StepStatus::Canceled, &[]),
        step("gate", StepStatus::Waiting, &[]),
        step("after-done", StepStatus::Pending, &["done"]),
        step("after-gate", StepStatus::Pending, &["done", "gate"]),
        step("after-gone", StepStatus::Pending, &["gone"]),
        step("root", StepStatus::Pending, &[]),
        step("retry", StepStatus::Interrupted, &[]),
    ];
    assert_eq!(
        StepCounts::of(&steps),
        counts(&[
            ("succeeded", 1),
            ("canceled", 1),
            ("waiting", 1),
            ("pending_unblocked", 2),
            ("pending_blocked", 2),
            ("interrupted", 1),
        ])
    );
}

#[test]
fn resume_without_a_retry_admits_only_a_paused_run_without_failed_or_interrupted_steps() {
    let ready = counts(&[("ready", 1), ("succeeded", 1)]);
    let gate_approved = counts(&[("pending_unblocked", 1), ("succeeded", 1)]);
    let interrupted = counts(&[("interrupted", 1), ("ready", 1)]);
    let failed = counts(&[("failed", 1), ("interrupted", 1)]);
    let failed_and_ready = counts(&[("failed", 1), ("ready", 1)]);
    assert_eq!(resume(Paused, &ready), Resume::Admit);
    assert_eq!(resume(Paused, &gate_approved), Resume::Admit);
    for blocked in [&interrupted, &failed, &failed_and_ready] {
        assert!(
            matches!(resume(Paused, blocked), Resume::Reject(_)),
            "{blocked:?}"
        );
    }
    assert!(matches!(
        resume(Failed, &counts(&[("failed", 1)])),
        Resume::Reject(_)
    ));
    for status in [Running, Waiting, Canceling, Succeeded, Canceled] {
        assert_eq!(resume(status, &ready), Resume::Unchanged, "{status:?}");
    }
}

#[test]
fn settle_keeps_final_runs_and_ends_a_canceling_run_with_its_last_attempt() {
    // (stored status, step counts, settled status for either owner)
    let table: &[(RunStatus, Entries, RunStatus)] = &[
        // Final statuses never change, whatever the steps say.
        (Succeeded, &[("running", 1)], Succeeded),
        (Failed, &[("ready", 1)], Failed),
        (Failed, &[("succeeded", 2)], Failed),
        (Canceled, &[("running", 1)], Canceled),
        (Canceled, &[("succeeded", 1)], Canceled),
        // A canceling run waits for every running attempt.
        (Canceling, &[("running", 1), ("canceled", 2)], Canceling),
        (Canceling, &[("running", 2), ("succeeded", 1)], Canceling),
        // With no attempt running it is canceled, also when the last attempt
        // succeeded, failed or was interrupted.
        (Canceling, &[("canceled", 3)], Canceled),
        (Canceling, &[("succeeded", 2), ("canceled", 1)], Canceled),
        (Canceling, &[("failed", 1), ("canceled", 1)], Canceled),
        (Canceling, &[("interrupted", 1), ("canceled", 1)], Canceled),
        (Canceling, &[("succeeded", 3)], Canceled),
    ];
    for (stored, entries, settled) in table {
        let counts = counts(entries);
        for owner in [RunOwner::Driver, RunOwner::None] {
            assert_eq!(
                settle(*stored, &counts, owner),
                *settled,
                "{stored:?}, {owner:?}, {entries:?}"
            );
        }
    }
    // A live run follows the step rules.
    let live: &[(Entries, RunStatus, RunStatus)] = &[
        (&[("ready", 1)], Running, Paused),
        (&[("waiting", 1)], Waiting, Waiting),
        (&[("failed", 1)], Failed, Failed),
        (&[("canceled", 1)], Canceled, Canceled),
    ];
    for &(entries, driver, none) in live {
        let counts = counts(entries);
        for stored in [Running, Waiting, Paused] {
            assert_eq!(
                settle(stored, &counts, RunOwner::Driver),
                driver,
                "{stored:?} {entries:?}"
            );
            assert_eq!(
                settle(stored, &counts, RunOwner::None),
                none,
                "{stored:?} {entries:?}"
            );
        }
    }
}

#[test]
fn a_cancellation_is_canceling_only_while_an_attempt_runs() {
    assert_eq!(
        cancellation(&counts(&[("running", 1), ("canceled", 2)])),
        Canceling
    );
    assert_eq!(
        cancellation(&counts(&[("canceled", 2), ("succeeded", 1)])),
        Canceled
    );
    assert_eq!(cancellation(&counts(&[])), Canceled);
}
