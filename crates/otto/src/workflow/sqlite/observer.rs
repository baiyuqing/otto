//! Bounded read-only queries; deliberately bypasses store setup and recovery.
use crate::workflow::observer::{Activity, Node, RunDetail, RunSummary, Snapshot};
use chrono::{DateTime, Utc};
use otto_storage::{Connection, OptionalExtension, Row, params};
use std::path::Path;

const RUN_LIMIT: usize = 100;
const STEP_LIMIT: usize = 256;
const TEXT_LIMIT: usize = 256;
const NEEDS_LIMIT: usize = 65_536;
const DIAGNOSTIC_LIMIT: usize = 2_048;
const FAILURE: &str = "workflow observer could not read persisted state";
const INVALID: &str = "workflow observer encountered invalid or oversized persisted state";

fn open(db: &Path) -> Result<Option<Connection>, String> {
    match std::fs::symlink_metadata(db) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(FAILURE.into()),
        Ok(metadata) if !metadata.is_file() => Err(FAILURE.into()),
        Ok(_) => Connection::open_read_only(db)
            .map(Some)
            .map_err(|_| FAILURE.into()),
    }
}

fn read_error(_: otto_storage::Error) -> String {
    FAILURE.into()
}

fn bounded(text: String, limit: usize) -> Result<String, String> {
    if text.chars().count() > limit {
        Err(INVALID.into())
    } else {
        Ok(text)
    }
}

fn raw_summary(row: &Row) -> otto_storage::Result<RunSummary> {
    Ok(RunSummary {
        id: row.get(0)?,
        workflow: row.get(1)?,
        status: row.get(2)?,
    })
}

fn summary(raw: RunSummary) -> Result<RunSummary, String> {
    Ok(RunSummary {
        id: bounded(raw.id, TEXT_LIMIT)?,
        workflow: bounded(raw.workflow, TEXT_LIMIT)?,
        status: bounded(raw.status, TEXT_LIMIT)?,
    })
}

pub(crate) fn snapshot(
    db: &Path,
    workspace: &str,
    selected: Option<&str>,
) -> Result<Snapshot, String> {
    let Some(connection) = open(db)? else {
        return Ok(Snapshot::default());
    };
    // A deferred transaction only: never acquires a workflow writer lease or
    // starts an IMMEDIATE/EXCLUSIVE transaction. All queries see one snapshot.
    connection
        .execute_batch("BEGIN DEFERRED")
        .map_err(read_error)?;
    let mut query = connection
        .prepare(
            "SELECT substr(id,1,257),substr(workflow,1,257),substr(status,1,257)
             FROM workflow_runs WHERE workspace=?1
             ORDER BY created_at DESC,id DESC LIMIT ?2",
        )
        .map_err(read_error)?;
    let mut rows = query
        .query(params![workspace, RUN_LIMIT])
        .map_err(read_error)?;
    let mut runs = Vec::new();
    while let Some(row) = rows.next().map_err(read_error)? {
        runs.push(summary(raw_summary(row).map_err(read_error)?)?);
    }
    let default_id = if selected.is_none() {
        connection
            .query_row(
                "SELECT id FROM workflow_runs WHERE workspace=?1
                 ORDER BY CASE status WHEN 'waiting' THEN 0 WHEN 'running' THEN 1 ELSE 2 END,
                          created_at DESC,id DESC LIMIT 1",
                params![workspace],
                |row| row.get::<String>(0),
            )
            .optional()
            .map_err(read_error)?
    } else {
        None
    };
    let selected = selected.or(default_id.as_deref());
    let detail = if let Some(id) = selected {
        let raw = connection
            .query_row(
                "SELECT substr(id,1,257),substr(workflow,1,257),substr(status,1,257)
                 FROM workflow_runs WHERE workspace=?1 AND id=?2",
                params![workspace, id],
                raw_summary,
            )
            .optional()
            .map_err(read_error)?;
        match raw {
            Some(raw) => Some(RunDetail {
                summary: summary(raw)?,
                steps: nodes(&connection, workspace, id)?,
            }),
            None => None,
        }
    } else {
        None
    };
    connection.execute_batch("COMMIT").map_err(read_error)?;
    Ok(Snapshot {
        runs,
        selected: detail,
    })
}

pub(crate) fn activity(db: &Path, workspace: &str) -> Result<Activity, String> {
    let Some(connection) = open(db)? else {
        return Ok(Activity::default());
    };
    connection
        .query_row(
            "SELECT count(CASE WHEN status='running' THEN 1 END),
                    count(CASE WHEN status='waiting' THEN 1 END)
             FROM workflow_runs WHERE workspace=?1",
            params![workspace],
            |row| {
                Ok(Activity {
                    running: row.get(0)?,
                    waiting: row.get(1)?,
                })
            },
        )
        .map_err(read_error)
}

fn nodes(connection: &Connection, workspace: &str, id: &str) -> Result<Vec<Node>, String> {
    let mut query = connection
        .prepare(
            "SELECT substr(s.id,1,257),substr(s.needs_json,1,65537),
                    substr(s.agent,1,257),substr(s.status,1,257),s.attempt,
                    substr(s.error,1,2048),substr(a.started_at,1,257),
                    substr(a.finished_at,1,257)
             FROM workflow_steps s JOIN workflow_runs r ON r.id=s.run_id
             LEFT JOIN workflow_attempts a ON a.run_id=s.run_id
                 AND a.step_id=s.id AND a.attempt=s.attempt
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
        let needs: String = bounded(row.get(1).map_err(read_error)?, NEEDS_LIMIT)?;
        let needs: Vec<String> = serde_json::from_str(&needs).map_err(|_| INVALID.to_owned())?;
        if needs.len() > STEP_LIMIT || needs.iter().any(|id| id.chars().count() > TEXT_LIMIT) {
            return Err(INVALID.into());
        }
        let attempt: i64 = row.get(4).map_err(read_error)?;
        let started: Option<String> = row.get(6).map_err(read_error)?;
        let finished: Option<String> = row.get(7).map_err(read_error)?;
        nodes.push(Node {
            id: bounded(row.get(0).map_err(read_error)?, TEXT_LIMIT)?,
            needs,
            agent: bounded(row.get(2).map_err(read_error)?, TEXT_LIMIT)?,
            status: bounded(row.get(3).map_err(read_error)?, TEXT_LIMIT)?,
            attempt: u32::try_from(attempt).map_err(|_| INVALID.to_owned())?,
            error: bounded(row.get(5).map_err(read_error)?, DIAGNOSTIC_LIMIT)?,
            elapsed_secs: elapsed(started, finished)?,
        });
    }
    Ok(nodes)
}

fn elapsed(started: Option<String>, finished: Option<String>) -> Result<Option<u64>, String> {
    let Some(started) = started else {
        return Ok(None);
    };
    let started = DateTime::parse_from_rfc3339(&started).map_err(|_| INVALID.to_owned())?;
    let finished = finished
        .map(|value| DateTime::parse_from_rfc3339(&value).map_err(|_| INVALID.to_owned()))
        .transpose()?
        .unwrap_or_else(|| Utc::now().fixed_offset());
    let seconds = finished.signed_duration_since(started).num_seconds();
    Ok(Some(
        u64::try_from(seconds).map_err(|_| INVALID.to_owned())?,
    ))
}

#[cfg(test)]
#[path = "observer_tests.rs"]
mod tests;
