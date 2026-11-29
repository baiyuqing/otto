//! Typed persistence operations for workflow runs and attempt history.
use super::contracts::*;
use super::error::Result;
pub trait WorkflowStore: Send + Sync {
    #[allow(clippy::too_many_arguments)]
    fn create_run(
        &self,
        id: &str,
        definition: &Definition,
        workspace: &str,
        profile: &str,
        provider: &str,
        model: &str,
        input: &str,
    ) -> Result<Run>;
    /// Atomic operation receipt, run creation and conversational subscription.
    #[allow(clippy::too_many_arguments)]
    fn create_origin_run(
        &self,
        id: &str,
        definition: &Definition,
        workspace: &str,
        runtime: &RuntimeIdentity,
        input: &str,
        session: &str,
        operation: &str,
    ) -> Result<(Run, bool)>;
    /// Reconcile an existing receipt before consulting today's mutable catalog.
    fn origin_run(&self, workspace: &str, session: &str, operation: &str) -> Result<Option<Run>>;
    /// Durable origin runs for this exact source session, never a replacement session.
    fn origin_runs(&self, workspace: &str, session: &str) -> Result<Vec<String>>;
    /// Ordered durable pending events, capped at 64 rows, for an exact destination.
    fn pending_events(
        &self,
        workspace: &str,
        session: &str,
        limit: usize,
    ) -> Result<Vec<EventRecord>>;
    /// Advance only after durable inbox enqueue or transcript input evidence.
    /// A sequence belonging to another source must never be acknowledged.
    fn acknowledge_event(&self, workspace: &str, session: &str, seq: i64) -> Result<()>;
    fn get_run(&self, id: &str) -> Result<Option<Run>>;
    fn fork_run(&self, id: &str, source_run_id: &str, after_step: &str) -> Result<Run>;
    fn claim_ready(&self, run_id: &str, step_id: &str, transcript_path: &str) -> Result<u32>;
    /// Records the result of a running attempt and settles the run.
    fn finish_attempt(
        &self,
        run_id: &str,
        step_id: &str,
        attempt: u32,
        result: std::result::Result<&str, &str>,
    ) -> Result<RunTransition>;
    /// Records a running attempt whose deadline expired as interrupted and
    /// settles the run.
    fn interrupt_attempt(
        &self,
        run_id: &str,
        step_id: &str,
        attempt: u32,
        error: &str,
    ) -> Result<RunTransition>;
    /// Settles every unfinished run of this workspace with no owner after
    /// its in-flight attempts are recorded: an attempt of a canceling run as
    /// canceled, which makes the run `canceled`, and any other attempt as
    /// interrupted, which makes its run `paused`. A run with a ready step also
    /// becomes `paused`. Idempotent: a paused run stays paused. Returns the
    /// number of in-flight attempts recorded.
    fn recover(&self, workspace: &str) -> Result<usize>;
    /// Interrupts the in-flight attempts of a running or waiting run,
    /// recording `error` on them, and settles the run with no owner: a run
    /// with an interrupted or ready step becomes `paused` for an explicit
    /// resume or retry. Any other run is left unchanged.
    fn pause_run(&self, run_id: &str, error: &str) -> Result<RunTransition>;
    fn request_approval(&self, id: &str, run_id: &str, step_id: &str) -> Result<ApprovalRequest>;
    /// Answers a pending gate request; see [`GateAnswer`]. The request must
    /// be pending, its step `waiting` and its run not final, or nothing is
    /// written and a conflict is returned. A rejection cancels every
    /// unfinished step that is not running and leaves the run `canceling`
    /// while an attempt runs, else `canceled`.
    fn respond(&self, request_id: &str, approved: bool) -> Result<GateAnswer>;
    /// Re-derives the run status from its steps for the driver that drives
    /// the run. Idempotent, so a driver may settle after every batch without
    /// duplicating events.
    fn settle(&self, run_id: &str) -> Result<RunTransition>;
    /// Re-admits one failed or interrupted step, reviving the steps a failure
    /// canceled, and leaves the run running.
    fn retry(&self, run_id: &str, step_id: &str) -> Result<()>;
    /// Resumes a run without retrying a step. A paused run with no failed or
    /// interrupted step becomes running and its unblocked pending steps ready;
    /// a paused run with such a step and a failed run are rejected with a
    /// conflict; a running, waiting, canceling or final run is left unchanged.
    fn resume(&self, run_id: &str) -> Result<()>;
    /// Records a running attempt that its driver stopped through the run's
    /// cancellation as canceled. A canceling run is settled, so its last
    /// attempt makes it `canceled`; any other run is left to the caller that
    /// stopped the attempt.
    fn cancel_attempt(&self, run_id: &str, step_id: &str, attempt: u32) -> Result<RunTransition>;
    /// Cancels every unfinished step that is not running, with its pending
    /// gate request, and leaves the run `canceling` while an attempt runs,
    /// else `canceled`. A final run is a conflict; a canceling run is left
    /// unchanged.
    fn cancel_run(&self, run_id: &str) -> Result<RunTransition>;
    /// One page of runs for the workspace, newest first.
    fn list_runs(&self, workspace: &str, query: &ListQuery) -> Result<Vec<Run>>;
    fn requests(&self, run_id: &str) -> Result<Vec<ApprovalRequest>>;
    fn request(&self, request_id: &str) -> Result<Option<ApprovalRequest>>;
    fn events(&self, run_id: &str, after: i64) -> Result<Vec<EventRecord>>;
    fn run_age_ms(&self, run_id: &str) -> Option<u128>;
}
