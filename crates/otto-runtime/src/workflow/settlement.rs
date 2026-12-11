//! Run settlement: the run status that follows from the stored run status,
//! the statuses of a run's steps and whether a driver owns the run, and what
//! a resume without a retried step does.
//!
//! The SQLite store applies [`settle`] in every transaction that changes a
//! step, so the stored run status is a function of the previous status, the
//! stored steps and the [`RunOwner`] the caller passes.

use super::contracts::{RunStatus, StepStatus};
use std::collections::HashSet;

/// Who acts on a run after the settling transaction commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RunOwner {
    /// The in-process driver of the run, or a controller call that launches a
    /// driver when the transaction leaves the run `running`: attempt results,
    /// approval requests, the driver's batch settle, a retry, a resume, a fork
    /// and an answered gate of a running or waiting run.
    Driver,
    /// No driver exists and none is launched: startup recovery, `pause_run`
    /// and an answered gate of a paused run.
    None,
}

/// The number of a run's steps in each status.
///
/// Pending steps are split in two. A pending step is *unblocked* when every
/// step it needs has succeeded: `advance_ready` makes it ready, but only in a
/// running or waiting run. A pending step is *blocked* when at least one step
/// it needs has not succeeded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StepCounts {
    pub(crate) pending_unblocked: usize,
    pub(crate) pending_blocked: usize,
    pub(crate) ready: usize,
    pub(crate) running: usize,
    pub(crate) waiting: usize,
    pub(crate) succeeded: usize,
    pub(crate) failed: usize,
    pub(crate) canceled: usize,
    pub(crate) interrupted: usize,
}

impl StepCounts {
    /// Counts `steps`, each given as (step id, status, ids of the steps it
    /// needs).
    pub(crate) fn of(steps: &[(String, StepStatus, Vec<String>)]) -> Self {
        let succeeded: HashSet<&str> = steps
            .iter()
            .filter(|(_, status, _)| *status == StepStatus::Succeeded)
            .map(|(id, _, _)| id.as_str())
            .collect();
        let mut counts = Self::default();
        for (_, status, needs) in steps {
            let slot = match status {
                StepStatus::Pending
                    if needs.iter().all(|need| succeeded.contains(need.as_str())) =>
                {
                    &mut counts.pending_unblocked
                }
                StepStatus::Pending => &mut counts.pending_blocked,
                StepStatus::Ready => &mut counts.ready,
                StepStatus::Running => &mut counts.running,
                StepStatus::Waiting => &mut counts.waiting,
                StepStatus::Succeeded => &mut counts.succeeded,
                StepStatus::Failed => &mut counts.failed,
                StepStatus::Canceled => &mut counts.canceled,
                StepStatus::Interrupted => &mut counts.interrupted,
            };
            *slot += 1;
        }
        counts
    }

    /// The number of steps that have not succeeded.
    fn unfinished(&self) -> usize {
        self.pending_unblocked
            + self.pending_blocked
            + self.ready
            + self.running
            + self.waiting
            + self.failed
            + self.canceled
            + self.interrupted
    }
}

/// The run status that follows from `counts` for `owner`. The first rule that
/// matches decides:
///
/// 1. No step is unfinished: `succeeded`.
/// 2. A step is running: `running`. Its attempt is in flight and its own
///    settle decides later, so a sibling that failed, timed out or is waiting
///    for a permit does not end the run while the attempt runs.
/// 3. A step is interrupted: `paused`, also when another step failed, is
///    ready or is waiting. An interrupted step runs again only after an
///    explicit retry.
/// 4. A step is ready: `running` for [`RunOwner::Driver`], which claims it;
///    `paused` for [`RunOwner::None`], since nothing claims it before an
///    explicit resume. This rule precedes the failed rule so that a retry of
///    an interrupted sibling of a failed step runs that sibling; the run
///    becomes `failed` when the sibling finishes.
/// 5. A step failed: `failed`. The store cancels the run's waiting gates and
///    their pending requests in the same transaction, as a failure does when
///    its attempt ends; a retry re-admits them.
/// 6. A step waits for an approval answer: `waiting`.
/// 7. A pending step is unblocked: `paused`. This is the state after a gate is
///    approved while the run is paused; a resume makes the step ready.
/// 8. Otherwise only canceled steps and pending steps that they block remain:
///    `canceled`.
pub(crate) fn next_status(counts: &StepCounts, owner: RunOwner) -> RunStatus {
    if counts.unfinished() == 0 {
        RunStatus::Succeeded
    } else if counts.running > 0 {
        RunStatus::Running
    } else if counts.interrupted > 0 {
        RunStatus::Paused
    } else if counts.ready > 0 {
        match owner {
            RunOwner::Driver => RunStatus::Running,
            RunOwner::None => RunStatus::Paused,
        }
    } else if counts.failed > 0 {
        RunStatus::Failed
    } else if counts.waiting > 0 {
        RunStatus::Waiting
    } else if counts.pending_unblocked > 0 {
        RunStatus::Paused
    } else {
        RunStatus::Canceled
    }
}

/// The run status a settling transaction records for a run whose stored
/// status is `stored`:
///
/// - `succeeded`, `failed` and `canceled` are final and stay unchanged.
/// - `canceling` follows [`cancellation`]: it stays `canceling` while an
///   attempt runs and becomes `canceled` when none does. The steps of a
///   canceling run never become ready again, so the owner does not matter.
/// - `running`, `waiting` and `paused` follow [`next_status`].
pub(crate) fn settle(stored: RunStatus, counts: &StepCounts, owner: RunOwner) -> RunStatus {
    match stored {
        RunStatus::Succeeded | RunStatus::Failed | RunStatus::Canceled => stored,
        RunStatus::Canceling => cancellation(counts),
        RunStatus::Running | RunStatus::Waiting | RunStatus::Paused => next_status(counts, owner),
    }
}

/// The run status a rejected gate or a cancel records after it canceled every
/// unfinished step that is not running: `canceling` while an attempt still
/// runs, because its effects are not over, else `canceled`.
pub(crate) fn cancellation(counts: &StepCounts) -> RunStatus {
    if counts.running > 0 {
        RunStatus::Canceling
    } else {
        RunStatus::Canceled
    }
}

/// What a resume without a retried step does to a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resume {
    /// Record `running`, make unblocked pending steps ready and settle for the
    /// driver that the controller launches.
    Admit,
    /// Leave the run unchanged: it is running, waiting, canceling, succeeded
    /// or canceled.
    Unchanged,
    /// Refuse with this conflict message: a step must be selected for retry.
    Reject(&'static str),
}

/// Decides a resume without a retried step for a run in `status` with
/// `counts`. A paused run is admitted only when no step failed or was
/// interrupted, because those steps run again only after an explicit retry;
/// a failed run always needs a retry.
pub(crate) fn resume(status: RunStatus, counts: &StepCounts) -> Resume {
    match status {
        RunStatus::Paused if counts.failed > 0 || counts.interrupted > 0 => Resume::Reject(
            "workflow run has a failed or interrupted step; select that step for retry",
        ),
        RunStatus::Paused => Resume::Admit,
        RunStatus::Failed => Resume::Reject("workflow run failed; select a failed step for retry"),
        RunStatus::Running
        | RunStatus::Waiting
        | RunStatus::Canceling
        | RunStatus::Succeeded
        | RunStatus::Canceled => Resume::Unchanged,
    }
}
