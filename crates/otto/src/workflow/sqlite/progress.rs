//! Step-state conversions and run progress/settlement transactions.

use super::*;
use crate::workflow::settlement::{RunOwner, StepCounts, next_status};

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

pub(super) fn copied_steps_at(
    transaction: &Transaction<'_>,
    run_id: &str,
    boundary_seq: i64,
) -> Result<HashMap<String, CopiedStep>, Error> {
    let mut statement = transaction
        .prepare(
            "SELECT e.step_id, e.seq, s.attempt, s.result, s.transcript_path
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

/// Derives the run status from its steps with [`next_status`] and writes it:
/// the single authority over run lifecycle. `owner` says whether a driver
/// claims the run's ready steps after this transaction. A status that does
/// not change writes no second event.
pub(super) fn settle_run(
    transaction: &Transaction<'_>,
    run_id: &str,
    owner: RunOwner,
) -> Result<(), Error> {
    let status = run_status(transaction, run_id)?;
    // A canceled run is owned by the caller that canceled it; terminal runs are
    // final.
    if matches!(
        status,
        RunStatus::Succeeded | RunStatus::Failed | RunStatus::Canceled
    ) {
        return Ok(());
    }
    let next = next_status(&step_counts(transaction, run_id)?, owner);
    if next == status {
        return Ok(());
    }
    transaction
        .execute(
            "UPDATE workflow_runs SET status = ?2, updated_at = ?3 WHERE id = ?1",
            params![run_id, next.as_str(), timestamp()],
        )
        .map_err(|_| op_error())?;
    let kind = match next {
        RunStatus::Running => "run_resumed",
        RunStatus::Waiting => "run_waiting",
        RunStatus::Paused => "run_paused",
        RunStatus::Succeeded => "run_succeeded",
        RunStatus::Failed => "run_failed",
        RunStatus::Canceled => "run_canceled",
    };
    event(transaction, run_id, kind, "", next.as_str())?;
    Ok(())
}
