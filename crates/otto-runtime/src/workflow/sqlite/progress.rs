//! Step-state conversions and run progress/settlement transactions.

use super::*;
use crate::workflow::settlement::{self, RunOwner, StepCounts};

impl StepKind {
    pub(super) fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "agent" => Ok(Self::Agent),
            "handoff" => Ok(Self::Handoff),
            "approval" => Ok(Self::Approval),
            _ => Err(corrupt()),
        }
    }
}

impl RunStatus {
    pub(super) fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "running" => Ok(Self::Running),
            "waiting" => Ok(Self::Waiting),
            "paused" => Ok(Self::Paused),
            "canceling" => Ok(Self::Canceling),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "canceled" => Ok(Self::Canceled),
            _ => Err(corrupt()),
        }
    }
}

impl StepStatus {
    pub(super) fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "pending" => Ok(Self::Pending),
            "ready" => Ok(Self::Ready),
            "running" => Ok(Self::Running),
            "waiting" => Ok(Self::Waiting),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "canceled" => Ok(Self::Canceled),
            "interrupted" => Ok(Self::Interrupted),
            _ => Err(corrupt()),
        }
    }
}

pub(super) fn advance_ready(transaction: &Transaction<'_>, run_id: &str) -> Result<(), Error> {
    let run_status: String = transaction
        .query_row(
            "SELECT status FROM workflow_runs WHERE id = ?1",
            [run_id],
            |row| row.get(0),
        )
        .map_err(|_| op_error())?;
    if !matches!(run_status.as_str(), "running" | "waiting") {
        return Ok(());
    }
    let pending = {
        let mut statement = transaction
            .prepare(
                "SELECT id, needs_json FROM workflow_steps
                 WHERE run_id = ?1 AND status = 'pending' ORDER BY position",
            )
            .map_err(|_| op_error())?;
        let rows = statement
            .query_map([run_id], |row| {
                Ok((row.get::<String>(0)?, row.get::<String>(1)?))
            })
            .map_err(|_| op_error())?;
        rows.collect::<otto_storage::Result<Vec<_>>>()
            .map_err(|_| op_error())?
    };
    for (step_id, encoded) in pending {
        let needs: Vec<String> = serde_json::from_str(&encoded).map_err(|_| op_error())?;
        let mut ready = true;
        for dependency in needs {
            let status: String = transaction
                .query_row(
                    "SELECT status FROM workflow_steps WHERE run_id = ?1 AND id = ?2",
                    params![run_id, dependency],
                    |row| row.get(0),
                )
                .map_err(|_| op_error())?;
            if status != "succeeded" {
                ready = false;
                break;
            }
        }
        if ready {
            transaction
                .execute(
                    "UPDATE workflow_steps SET status = 'ready' WHERE run_id = ?1 AND id = ?2",
                    params![run_id, step_id],
                )
                .map_err(|_| op_error())?;
            event(transaction, run_id, "step_ready", &step_id, "ready")?;
        }
    }
    Ok(())
}

/// The steps of `run_id` that succeeded at or before `boundary_seq`, by step
/// id. Each names the run, step and attempt that own its result: the step
/// itself, or, for a step that was copied into `run_id` by a fork, the
/// reference that fork recorded.
pub(super) fn copied_steps_at(
    transaction: &Transaction<'_>,
    run_id: &str,
    boundary_seq: i64,
) -> Result<HashMap<String, CopiedStep>, Error> {
    let mut statement = transaction
        .prepare(
            "SELECT e.step_id, e.seq, s.attempt, s.result, s.transcript_path,
                    COALESCE(s.source_run_id, s.run_id), COALESCE(s.source_step_id, s.id),
                    COALESCE(s.source_attempt, s.attempt)
             FROM workflow_events e
             JOIN workflow_steps s ON s.run_id = e.run_id AND s.id = e.step_id
             WHERE e.run_id = ?1 AND e.seq <= ?2
               AND e.kind IN ('step_succeeded','approval_approved')
             ORDER BY e.seq",
        )
        .map_err(|_| op_error())?;
    let rows = statement
        .query_map(params![run_id, boundary_seq], |row| {
            Ok((
                row.get::<String>(0)?,
                CopiedStep {
                    seq: row.get(1)?,
                    attempt: row.get(2)?,
                    result: row.get(3)?,
                    transcript_path: row.get(4)?,
                    source_run_id: row.get(5)?,
                    source_step_id: row.get(6)?,
                    source_attempt: row.get(7)?,
                },
            ))
        })
        .map_err(|_| op_error())?;
    rows.collect::<otto_storage::Result<HashMap<_, _>>>()
        .map_err(|_| op_error())
}

/// The stored status of `run_id`.
pub(super) fn run_status(transaction: &Transaction<'_>, run_id: &str) -> Result<RunStatus, Error> {
    let status: String = transaction
        .query_row(
            "SELECT status FROM workflow_runs WHERE id = ?1",
            [run_id],
            |row| row.get(0),
        )
        .map_err(|_| op_error())?;
    RunStatus::parse(&status)
}

/// The number of the run's steps in each status, with pending steps split by
/// whether every step they need has succeeded.
pub(super) fn step_counts(
    transaction: &Transaction<'_>,
    run_id: &str,
) -> Result<StepCounts, Error> {
    let mut statement = transaction
        .prepare("SELECT id, status, needs_json FROM workflow_steps WHERE run_id = ?1")
        .map_err(|_| op_error())?;
    let rows = statement
        .query_map([run_id], |row| {
            Ok((
                row.get::<String>(0)?,
                row.get::<String>(1)?,
                row.get::<String>(2)?,
            ))
        })
        .map_err(|_| op_error())?;
    let mut steps = Vec::new();
    for row in rows {
        let (id, status, needs) = row.map_err(|_| op_error())?;
        let needs: Vec<String> = serde_json::from_str(&needs).map_err(|_| corrupt())?;
        steps.push((id, StepStatus::parse(&status)?, needs));
    }
    Ok(StepCounts::of(&steps))
}

/// Derives the run status from its stored status and steps with
/// [`settlement::settle`] and writes it: the single authority over run
/// lifecycle. `owner` says whether a driver claims the run's ready steps
/// after this transaction. A status that does not change writes no event.
/// A run that becomes `failed` cancels its waiting gates and their pending
/// requests, as the failure of an attempt does.
pub(super) fn settle_run(
    transaction: &Transaction<'_>,
    run_id: &str,
    owner: RunOwner,
) -> Result<RunTransition, Error> {
    let before = run_status(transaction, run_id)?;
    let after = settlement::settle(before, &step_counts(transaction, run_id)?, owner);
    if after == RunStatus::Failed && before != RunStatus::Failed {
        transaction
            .execute(
                "UPDATE workflow_steps SET status = 'canceled'
                 WHERE run_id = ?1 AND status = 'waiting'",
                [run_id],
            )
            .map_err(|_| op_error())?;
        cancel_unanswerable_requests(transaction, run_id)?;
    }
    record_status(transaction, run_id, before, after)
}

/// Writes `after` and its run event when it differs from `before`.
pub(super) fn record_status(
    transaction: &Transaction<'_>,
    run_id: &str,
    before: RunStatus,
    after: RunStatus,
) -> Result<RunTransition, Error> {
    let transition = RunTransition { before, after };
    if after == before {
        return Ok(transition);
    }
    let changed = transaction
        .execute(
            "UPDATE workflow_runs SET status = ?3, updated_at = ?4
             WHERE id = ?1 AND status = ?2",
            params![run_id, before.as_str(), after.as_str(), timestamp()],
        )
        .map_err(|_| op_error())?;
    if changed != 1 {
        return Err(op_error());
    }
    let kind = match after {
        RunStatus::Running => "run_resumed",
        RunStatus::Waiting => "run_waiting",
        RunStatus::Paused => "run_paused",
        RunStatus::Canceling => "run_canceling",
        RunStatus::Succeeded => "run_succeeded",
        RunStatus::Failed => "run_failed",
        RunStatus::Canceled => "run_canceled",
    };
    event(transaction, run_id, kind, "", after.as_str())?;
    Ok(transition)
}

/// Cancels the pending approval requests of `run_id` whose step no longer
/// waits for an answer, so a request is pending exactly while its gate step
/// is `waiting`. Every transaction that moves a gate step out of `waiting`
/// other than by answering its request calls this.
pub(super) fn cancel_unanswerable_requests(
    transaction: &Transaction<'_>,
    run_id: &str,
) -> Result<(), Error> {
    transaction
        .execute(
            "UPDATE workflow_requests SET status = 'canceled', responded_at = ?2
             WHERE run_id = ?1 AND status = 'pending'
               AND step_id NOT IN (
                   SELECT id FROM workflow_steps WHERE run_id = ?1 AND status = 'waiting'
               )",
            params![run_id, timestamp()],
        )
        .map_err(|_| op_error())?;
    Ok(())
}

/// Records a cancellation that a rejected gate or `cancel` decided: every
/// unfinished step that is not running becomes `canceled`, with its pending
/// approval request, and the run becomes what [`settlement::cancellation`]
/// says. A running attempt is left running; its driver records it as
/// canceled when it ends, and the last one settles the run to `canceled`.
pub(super) fn cancel_unfinished(
    transaction: &Transaction<'_>,
    run_id: &str,
) -> Result<RunTransition, Error> {
    let before = run_status(transaction, run_id)?;
    transaction
        .execute(
            "UPDATE workflow_steps SET status = 'canceled'
             WHERE run_id = ?1 AND status IN ('pending','ready','waiting','interrupted')",
            [run_id],
        )
        .map_err(|_| op_error())?;
    cancel_unanswerable_requests(transaction, run_id)?;
    let after = settlement::cancellation(&step_counts(transaction, run_id)?);
    record_status(transaction, run_id, before, after)
}
