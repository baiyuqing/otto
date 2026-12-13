//! One admitted, empty-text notification turn.
//!
//! A wake exists so a frontend can deliver sub-agent notifications without
//! racing a user turn: the claim is taken under the same admission rule as a
//! prompt, and the turn runs at most once.
//!
//! Lifetime: the claim is held by an [`Admission`], so dropping a
//! [`WakeOperation`] without running it releases the claim.
//!
//! A wake turn runs in one of two ways. [`WakeOperation::run`] is the direct
//! way (terminal frontends): no task exists, so when the wake resumes an
//! interrupted turn, `run` begins the resumed task and runs its journaled
//! follow-ups after the turn. `Controller::run_with_channel` with `Step::Wake`
//! (serve, ACP) begins the resumed task itself before the step, adopts the
//! follow-ups and runs them after the step, so it calls
//! `WakeOperation::run_in_task`, which skips the follow-up run.

use otto_agent::EventSink;
use otto_core::agent_error::AgentError;
use otto_turn_limits::budget::{BudgetScope, TurnBudget};
use tokio_util::sync::CancellationToken;

use super::{Admission, CLOSED, Controller};

/// A claimed wake turn. Run it, or drop it to release the claim.
pub struct WakeOperation<'a> {
    controller: &'a Controller,
    admission: Option<Admission<'a>>,
    /// The session's root with a step counter for this wake turn, decided when
    /// the claim was made.
    budget: TurnBudget,
    /// Whether this wake resumes the interrupted turn of the session, decided
    /// when the claim was made, while no task was active.
    resumes: bool,
}

impl<'a> WakeOperation<'a> {
    pub(super) fn new(
        controller: &'a Controller,
        admission: Admission<'a>,
        budget: TurnBudget,
    ) -> Self {
        // Decided before the turn runs: running it records a new turn. The
        // value does not say who runs the follow-ups: `run` runs them, and
        // `run_in_task` leaves them to the task `run_with_channel` began.
        let resumes = controller.resumable_interrupted_turn()
            && controller
                .runner()
                .is_ok_and(|runner| !runner.task_control().is_active());
        Self {
            controller,
            admission: Some(admission),
            budget,
            resumes,
        }
    }

    /// Whether this wake turn resumes a turn that process loss interrupted and
    /// still has its automatic resume. It is false when the session's resumes
    /// are used up, and when a task is already active. The value is fixed when
    /// the claim is made. [`Self::run`] runs the interrupted task's journaled
    /// follow-ups when it is true.
    pub fn resumes_interrupted_turn(&self) -> bool {
        self.resumes
    }

    /// The budget this wake turn runs under; an approval continuation of the
    /// turn continues it.
    pub(super) fn budget(&self) -> &TurnBudget {
        &self.budget
    }

    /// Executes the claimed turn once with empty user text, which is how the
    /// agent signals "deliver pending notifications".
    pub async fn run(
        self,
        emit: EventSink<'_>,
        cancel: &CancellationToken,
    ) -> Result<(), AgentError> {
        self.run_turn(emit, cancel, true).await
    }

    /// [`Self::run`] for a wake step inside `Controller::run_with_channel`.
    /// That call began the task before the step: for a resuming wake the task
    /// adopted the interrupted task's journaled follow-ups and runs them after
    /// the step. A second `begin_resuming` here would fail with "a task is
    /// already active", so this runs the turn only.
    pub(super) async fn run_in_task(
        self,
        emit: EventSink<'_>,
        cancel: &CancellationToken,
    ) -> Result<(), AgentError> {
        self.run_turn(emit, cancel, false).await
    }

    async fn run_turn(
        mut self,
        emit: EventSink<'_>,
        cancel: &CancellationToken,
        run_resumed_followups: bool,
    ) -> Result<(), AgentError> {
        let Some(admission) = self.admission.take() else {
            return Err(AgentError::Other(CLOSED.to_string()));
        };
        // The claim is no longer releasable by `request_close`: it started.
        if !self.controller.lock().start_wake(admission.generation) {
            return Err(AgentError::Other(CLOSED.to_string()));
        }
        let runner = match self.controller.runner() {
            Ok(runner) => runner,
            Err(message) => {
                drop(admission);
                return Err(AgentError::Other(message));
            }
        };
        let resumes = self.resumes;
        let mut result = runner
            .run_with_system_context(
                "",
                "",
                BudgetScope::Shared(self.budget.clone()),
                &mut *emit,
                cancel,
            )
            .await;
        // A wake turn that resumed an interrupted task runs the follow-ups
        // that task had scheduled and not yet started. Inside a task the
        // caller's follow-up loop does it.
        if run_resumed_followups && result.is_ok() && resumes && !cancel.is_cancelled() {
            result = self
                .controller
                .run_resumed_followups(&runner, &mut *emit, cancel)
                .await;
        }
        drop(admission);
        result
    }

    /// Releases an unstarted claim. Dropping does the same.
    pub fn cancel(self) {}
}
