//! Bounded read-only step and event queries; shares the open, bound and
//! timestamp rules of the run projection and bypasses store setup.
use super::observer::{
    DIAGNOSTIC_LIMIT, INVALID, TEXT_LIMIT, bounded, open, read_error, seconds_between, timestamp,
};
use crate::workflow::observer::{
    ApprovalRequest, AttemptSummary, Event, EventPage, StepDetail, StepSource,
};
use chrono::{DateTime, FixedOffset, Utc};
use otto_storage::{Connection, OptionalExtension, Row, params};
use std::path::Path;

/// Attempts and per-step events returned; one more row is read to detect more.
const LIST_LIMIT: usize = 64;

/// Splits a value read with `substr(.., 1, 2049)` into at most 2,048
/// characters and whether anything was cut off.
fn excerpt(text: String) -> (String, bool) {
    if text.chars().count() > DIAGNOSTIC_LIMIT {
        (text.chars().take(DIAGNOSTIC_LIMIT).collect(), true)
    } else {
        (text, false)
    }
}

fn number(value: i64) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| INVALID.to_owned())
}

fn checked_timestamp(text: String) -> Result<String, String> {
    let text = bounded(text, TEXT_LIMIT)?;
    timestamp(&text)?;
    Ok(text)
}

pub(crate) fn step(
    db: &Path,
    workspace: &str,
    run: &str,
    step: &str,
) -> Result<Option<StepDetail>, String> {
    let Some(connection) = open(db)? else {
        return Ok(None);
    };
    // A deferred transaction only: one snapshot, no writer lease.
    connection
        .execute_batch("BEGIN DEFERRED")
        .map_err(read_error)?;
    let now = Utc::now().fixed_offset();
    // The join on `workflow_runs.workspace` scopes every later query: they run
    // only for a (run, step) found here.
    let header = connection
        .query_row(
            &format!(
                "SELECT substr(s.kind,1,257),substr(s.status,1,257),s.attempt,
                        substr(s.prompt,1,{0}),substr(s.result,1,{0}),
                        substr(s.source_run_id,1,257),substr(s.source_step_id,1,257),
                        s.source_attempt
                 FROM workflow_steps s JOIN workflow_runs r ON r.id=s.run_id
                 WHERE r.workspace=?1 AND r.id=?2 AND s.id=?3",
                DIAGNOSTIC_LIMIT + 1
            ),
            params![workspace, run, step],
            |row| {
                Ok((
                    row.get::<String>(0)?,
                    row.get::<String>(1)?,
                    row.get::<i64>(2)?,
                    row.get::<String>(3)?,
                    row.get::<String>(4)?,
                    row.get::<Option<String>>(5)?,
                    row.get::<Option<String>>(6)?,
                    row.get::<Option<i64>>(7)?,
                ))
            },
        )
        .optional()
        .map_err(read_error)?;
    let Some((kind, status, attempt, prompt, result, source_run, source_step, source_attempt)) =
        header
    else {
        connection.execute_batch("COMMIT").map_err(read_error)?;
        return Ok(None);
    };
    let (prompt, prompt_truncated) = excerpt(prompt);
    let (result, result_truncated) = excerpt(result);
    let source = match (source_run, source_step) {
        (Some(run_id), Some(step_id)) => Some(StepSource {
            run_id: bounded(run_id, TEXT_LIMIT)?,
            step_id: bounded(step_id, TEXT_LIMIT)?,
            attempt: source_attempt.map(number).transpose()?,
        }),
        _ => None,
    };
    let mut attempts = attempts(&connection, run, step, now)?;
    let attempts_truncated = attempts.len() > LIST_LIMIT;
    attempts.truncate(LIST_LIMIT);
    attempts.reverse();
    let mut events = step_events(&connection, run, step)?;
    let events_truncated = events.len() > LIST_LIMIT;
    events.truncate(LIST_LIMIT);
    events.reverse();
    let approval = approval(&connection, run, step)?;
    connection.execute_batch("COMMIT").map_err(read_error)?;
    Ok(Some(StepDetail {
        run: run.to_owned(),
        step: step.to_owned(),
        kind: bounded(kind, TEXT_LIMIT)?,
        status: bounded(status, TEXT_LIMIT)?,
        attempt: u32::try_from(attempt).map_err(|_| INVALID.to_owned())?,
        prompt,
        prompt_truncated,
        result,
        result_truncated,
        source,
        attempts,
        attempts_truncated,
        approval,
        events,
        events_truncated,
    }))
}

/// The newest `LIST_LIMIT + 1` attempts, newest first.
fn attempts(
    connection: &Connection,
    run: &str,
    step: &str,
    now: DateTime<FixedOffset>,
) -> Result<Vec<AttemptSummary>, String> {
    let mut query = connection
        .prepare(&format!(
            "SELECT attempt,substr(status,1,257),substr(started_at,1,257),
                    substr(finished_at,1,257),substr(error,1,{DIAGNOSTIC_LIMIT})
             FROM workflow_attempts WHERE run_id=?1 AND step_id=?2
             ORDER BY attempt DESC LIMIT ?3"
        ))
        .map_err(read_error)?;
    let mut rows = query
        .query(params![run, step, LIST_LIMIT + 1])
        .map_err(read_error)?;
    let mut attempts = Vec::new();
    while let Some(row) = rows.next().map_err(read_error)? {
        attempts.push(attempt_summary(row, now)?);
    }
    Ok(attempts)
}

fn attempt_summary(row: &Row, now: DateTime<FixedOffset>) -> Result<AttemptSummary, String> {
    let attempt: i64 = row.get(0).map_err(read_error)?;
    let status = bounded(row.get(1).map_err(read_error)?, TEXT_LIMIT)?;
    let started_at = checked_timestamp(row.get(2).map_err(read_error)?)?;
    let finished_at: Option<String> = row.get(3).map_err(read_error)?;
    let finished_at = finished_at.map(checked_timestamp).transpose()?;
    let start = timestamp(&started_at)?;
    let elapsed_secs = match &finished_at {
        Some(end) => Some(seconds_between(start, timestamp(end)?)),
        None if status == "running" => Some(seconds_between(start, now)),
        None => None,
    };
    Ok(AttemptSummary {
        attempt: number(attempt)?,
        status,
        started_at,
        finished_at,
        elapsed_secs,
        error: row.get(4).map_err(read_error)?,
    })
}

fn approval(
    connection: &Connection,
    run: &str,
    step: &str,
) -> Result<Option<ApprovalRequest>, String> {
    let row = connection
        .query_row(
            &format!(
                "SELECT substr(id,1,257),substr(status,1,257),substr(prompt,1,{}),
                        substr(created_at,1,257),substr(responded_at,1,257)
                 FROM workflow_requests WHERE run_id=?1 AND step_id=?2",
                DIAGNOSTIC_LIMIT + 1
            ),
            params![run, step],
            |row| {
                Ok((
                    row.get::<String>(0)?,
                    row.get::<String>(1)?,
                    row.get::<String>(2)?,
                    row.get::<String>(3)?,
                    row.get::<Option<String>>(4)?,
                ))
            },
        )
        .optional()
        .map_err(read_error)?;
    let Some((id, status, prompt, created_at, responded_at)) = row else {
        return Ok(None);
    };
    let (prompt, prompt_truncated) = excerpt(prompt);
    Ok(Some(ApprovalRequest {
        id: bounded(id, TEXT_LIMIT)?,
        status: bounded(status, TEXT_LIMIT)?,
        prompt,
        prompt_truncated,
        created_at: checked_timestamp(created_at)?,
        responded_at: responded_at.map(checked_timestamp).transpose()?,
    }))
}

const EVENT_COLUMNS: &str = "seq,substr(occurred_at,1,257),substr(kind,1,257),
    substr(step_id,1,257),substr(status,1,257)";

fn event(row: &Row) -> Result<Event, String> {
    let text = |index: usize| -> Result<String, String> {
        bounded(row.get(index).map_err(read_error)?, TEXT_LIMIT)
    };
    Ok(Event {
        seq: row.get(0).map_err(read_error)?,
        occurred_at: checked_timestamp(row.get(1).map_err(read_error)?)?,
        kind: text(2)?,
        step_id: text(3)?,
        status: text(4)?,
    })
}

/// The newest `LIST_LIMIT + 1` events of one step, newest first.
fn step_events(connection: &Connection, run: &str, step: &str) -> Result<Vec<Event>, String> {
    let mut query = connection
        .prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM workflow_events
             WHERE run_id=?1 AND step_id=?2 ORDER BY seq DESC LIMIT ?3"
        ))
        .map_err(read_error)?;
    let mut rows = query
        .query(params![run, step, LIST_LIMIT + 1])
        .map_err(read_error)?;
    let mut events = Vec::new();
    while let Some(row) = rows.next().map_err(read_error)? {
        events.push(event(row)?);
    }
    Ok(events)
}

pub(crate) fn events(
    db: &Path,
    workspace: &str,
    run: &str,
    after: i64,
    limit: usize,
) -> Result<Option<EventPage>, String> {
    let Some(connection) = open(db)? else {
        return Ok(None);
    };
    connection
        .execute_batch("BEGIN DEFERRED")
        .map_err(read_error)?;
    let exists = connection
        .query_row(
            "SELECT 1 FROM workflow_runs WHERE workspace=?1 AND id=?2",
            params![workspace, run],
            |row| row.get::<i64>(0),
        )
        .optional()
        .map_err(read_error)?;
    if exists.is_none() {
        connection.execute_batch("COMMIT").map_err(read_error)?;
        return Ok(None);
    }
    let mut events = Vec::new();
    {
        let mut query = connection
            .prepare(&format!(
                "SELECT {EVENT_COLUMNS} FROM workflow_events
                 WHERE run_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3"
            ))
            .map_err(read_error)?;
        let mut rows = query
            .query(params![run, after, limit + 1])
            .map_err(read_error)?;
        while let Some(row) = rows.next().map_err(read_error)? {
            events.push(event(row)?);
        }
    }
    connection.execute_batch("COMMIT").map_err(read_error)?;
    let more = events.len() > limit;
    events.truncate(limit);
    let next_after = events.last().map_or(after, |event| event.seq);
    Ok(Some(EventPage {
        events,
        next_after,
        more,
    }))
}

#[cfg(test)]
#[path = "observer_step_tests.rs"]
mod tests;
