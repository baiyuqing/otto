//! Bounded read-only queries; deliberately bypasses store setup and recovery.
use crate::workflow::observer::{Node, RunDetail, RunList, RunSummary};
use chrono::{DateTime, FixedOffset, Utc};
use otto_storage::{Connection, OptionalExtension, Row, params};
use std::path::Path;

const STEP_LIMIT: usize = 256;
pub(super) const TEXT_LIMIT: usize = 256;
const NEEDS_LIMIT: usize = 65_536;
pub(super) const DIAGNOSTIC_LIMIT: usize = 2_048;
const INPUT_LIMIT: usize = 512;
pub(super) const FAILURE: &str = "workflow observer could not read persisted state";
pub(super) const INVALID: &str =
    "workflow observer encountered invalid or oversized persisted state";

pub(super) fn open(db: &Path) -> Result<Option<Connection>, String> {
    match std::fs::symlink_metadata(db) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(FAILURE.into()),
        Ok(metadata) if !metadata.is_file() => Err(FAILURE.into()),
        Ok(_) => Connection::open_read_only(db)
            .map(Some)
            .map_err(|_| FAILURE.into()),
    }
}

pub(super) fn read_error(_: otto_storage::Error) -> String {
    FAILURE.into()
}

pub(super) fn bounded(text: String, limit: usize) -> Result<String, String> {
    if text.chars().count() > limit {
        Err(INVALID.into())
    } else {
        Ok(text)
    }
}

pub(super) fn timestamp(text: &str) -> Result<DateTime<FixedOffset>, String> {
    DateTime::parse_from_rfc3339(text).map_err(|_| INVALID.to_owned())
}

pub(super) fn seconds_between(start: DateTime<FixedOffset>, end: DateTime<FixedOffset>) -> u64 {
    u64::try_from(end.signed_duration_since(start).num_seconds()).unwrap_or(0)
}

const RUN_COLUMNS: &str = "substr(id,1,257),substr(workflow,1,257),substr(status,1,257),
    substr(created_at,1,257),substr(updated_at,1,257)";

/// Reads columns 0..5 of [`RUN_COLUMNS`].
fn summary(row: &Row, now: DateTime<FixedOffset>) -> Result<RunSummary, String> {
    let text = |index: usize| -> Result<String, String> {
        bounded(row.get(index).map_err(read_error)?, TEXT_LIMIT)
    };
    let status = text(2)?;
    let created_at = text(3)?;
    let updated_at = text(4)?;
    let created = timestamp(&created_at)?;
    let updated = timestamp(&updated_at)?;
    let end = match status.as_str() {
        "succeeded" | "failed" | "canceled" => updated,
        _ => now,
    };
    Ok(RunSummary {
        id: text(0)?,
        workflow: text(1)?,
        status,
        created_at,
        elapsed_secs: seconds_between(created, end),
    })
}

pub(crate) fn runs(db: &Path, workspace: &str, limit: usize) -> Result<RunList, String> {
    let Some(connection) = open(db)? else {
        return Ok(RunList::default());
    };
    // A deferred transaction only: never acquires a workflow writer lease or
    // starts an IMMEDIATE/EXCLUSIVE transaction. Both queries see one snapshot.
    connection
        .execute_batch("BEGIN DEFERRED")
        .map_err(read_error)?;
    let (running, waiting, total): (usize, usize, usize) = connection
        .query_row(
            "SELECT count(CASE WHEN status='running' THEN 1 END),
                    count(CASE WHEN status='waiting' THEN 1 END),count(*)
             FROM workflow_runs WHERE workspace=?1",
            params![workspace],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(read_error)?;
    let now = Utc::now().fixed_offset();
    let mut runs = Vec::new();
    if limit > 0 {
        let mut query = connection
            .prepare(&format!(
                "SELECT {RUN_COLUMNS} FROM workflow_runs WHERE workspace=?1
                 ORDER BY created_at DESC,id DESC LIMIT ?2"
            ))
            .map_err(read_error)?;
        let mut rows = query.query(params![workspace, limit]).map_err(read_error)?;
        while let Some(row) = rows.next().map_err(read_error)? {
            runs.push(summary(row, now)?);
        }
    }
    connection.execute_batch("COMMIT").map_err(read_error)?;
    Ok(RunList {
        runs,
        running,
        waiting,
        truncated: total > limit,
    })
}

pub(crate) fn run(db: &Path, workspace: &str, id: &str) -> Result<Option<RunDetail>, String> {
    let Some(connection) = open(db)? else {
        return Ok(None);
    };
    connection
        .execute_batch("BEGIN DEFERRED")
        .map_err(read_error)?;
    let now = Utc::now().fixed_offset();
    let header = connection
        .query_row(
            &format!(
                "SELECT {RUN_COLUMNS},substr(model,1,257),substr(forked_from_run_id,1,257),
                        substr(input,1,{})
                 FROM workflow_runs WHERE workspace=?1 AND id=?2",
                INPUT_LIMIT + 1
            ),
            params![workspace, id],
            |row| Ok(summary(row, now).map(|summary| (summary, detail_fields(row)))),
        )
        .optional()
        .map_err(read_error)?;
    let detail = match header {
        None => None,
        Some(parsed) => {
            let (summary, fields) = parsed?;
            let (model, forked, input) = fields.map_err(read_error)?;
            let model = bounded(model, TEXT_LIMIT)?;
            let forked_from_run_id = forked.map(|id| bounded(id, TEXT_LIMIT)).transpose()?;
            let input_truncated = input.chars().count() > INPUT_LIMIT;
            let input = input.chars().take(INPUT_LIMIT).collect();
            Some(RunDetail {
                steps: nodes(&connection, workspace, id, now)?,
                summary,
                model,
                forked_from_run_id,
                input,
                input_truncated,
            })
        }
    };
    connection.execute_batch("COMMIT").map_err(read_error)?;
    Ok(detail)
}

fn detail_fields(row: &Row) -> otto_storage::Result<(String, Option<String>, String)> {
    Ok((row.get(5)?, row.get(6)?, row.get(7)?))
}

fn nodes(
    connection: &Connection,
    workspace: &str,
    id: &str,
    now: DateTime<FixedOffset>,
) -> Result<Vec<Node>, String> {
    // An approval step has no attempt rows; its interval is the request's
    // creation and response. Other kinds use the current attempt row.
    let mut query = connection
        .prepare(
            "SELECT substr(s.id,1,257),substr(s.kind,1,257),substr(s.needs_json,1,65537),
                    substr(s.agent,1,257),substr(s.status,1,257),s.attempt,
                    substr(s.error,1,2048),
                    CASE WHEN s.kind='approval' THEN substr(q.created_at,1,257)
                         ELSE substr(a.started_at,1,257) END,
                    CASE WHEN s.kind='approval' THEN substr(q.responded_at,1,257)
                         ELSE substr(a.finished_at,1,257) END,
                    s.source_run_id IS NOT NULL
             FROM workflow_steps s JOIN workflow_runs r ON r.id=s.run_id
             LEFT JOIN workflow_attempts a ON a.run_id=s.run_id
                 AND a.step_id=s.id AND a.attempt=s.attempt
             LEFT JOIN workflow_requests q ON q.run_id=s.run_id AND q.step_id=s.id
             WHERE r.workspace=?1 AND r.id=?2
             ORDER BY s.position,s.id LIMIT ?3",
        )
        .map_err(read_error)?;
    let mut rows = query
        .query(params![workspace, id, STEP_LIMIT + 1])
        .map_err(read_error)?;
    let mut nodes = Vec::new();
    while let Some(row) = rows.next().map_err(read_error)? {
        if nodes.len() == STEP_LIMIT {
            return Err(INVALID.into());
        }
        let needs: String = bounded(row.get(2).map_err(read_error)?, NEEDS_LIMIT)?;
        let needs: Vec<String> = serde_json::from_str(&needs).map_err(|_| INVALID.to_owned())?;
        if needs.len() > STEP_LIMIT || needs.iter().any(|id| id.chars().count() > TEXT_LIMIT) {
            return Err(INVALID.into());
        }
        let attempt: i64 = row.get(5).map_err(read_error)?;
        let started_at: Option<String> = row.get(7).map_err(read_error)?;
        let finished_at: Option<String> = row.get(8).map_err(read_error)?;
        let reused: i64 = row.get(9).map_err(read_error)?;
        let status = bounded(row.get(4).map_err(read_error)?, TEXT_LIMIT)?;
        let started_at = started_at
            .map(|text| bounded(text, TEXT_LIMIT))
            .transpose()?;
        let finished_at = finished_at
            .map(|text| bounded(text, TEXT_LIMIT))
            .transpose()?;
        nodes.push(Node {
            id: bounded(row.get(0).map_err(read_error)?, TEXT_LIMIT)?,
            kind: bounded(row.get(1).map_err(read_error)?, TEXT_LIMIT)?,
            needs,
            agent: bounded(row.get(3).map_err(read_error)?, TEXT_LIMIT)?,
            attempt: u32::try_from(attempt).map_err(|_| INVALID.to_owned())?,
            error: bounded(row.get(6).map_err(read_error)?, DIAGNOSTIC_LIMIT)?,
            elapsed_secs: elapsed(&started_at, &finished_at, &status, now)?,
            started_at,
            finished_at,
            reused: reused != 0,
            status,
        });
    }
    Ok(nodes)
}

/// Both timestamps are validated whenever present. A step with a start but no
/// end grows only while its status is `running` or `waiting`; an interrupted
/// attempt has no end and must not keep growing.
fn elapsed(
    started: &Option<String>,
    finished: &Option<String>,
    status: &str,
    now: DateTime<FixedOffset>,
) -> Result<Option<u64>, String> {
    let started = started.as_deref().map(timestamp).transpose()?;
    let finished = finished.as_deref().map(timestamp).transpose()?;
    Ok(match (started, finished) {
        (Some(start), Some(end)) => Some(seconds_between(start, end)),
        (Some(start), None) if matches!(status, "running" | "waiting") => {
            Some(seconds_between(start, now))
        }
        _ => None,
    })
}

#[cfg(test)]
#[path = "observer_tests.rs"]
mod tests;
