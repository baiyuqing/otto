//! SQLite adapter of [`crate::store::Store`]: `~/.otto/workflow-runs.db`.
//! SQL is confined to this file.

use crate::engine::{Outcome, RunState};
use crate::store::{AttemptRecord, Change, Error, Event, NewRun, Result, Run, Store, Submitted};
use crate::validate::Bundle;
use otto_storage::drivers::sqlite::SqliteDriver;
use otto_storage::{Connection, OpenOptions, OptionalExtension, SqlDriver, params};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

const SCHEMA_VERSION: i64 = 1;

// SECTION: schema

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS runs (
    id TEXT PRIMARY KEY,
    workspace TEXT NOT NULL,
    name TEXT NOT NULL,
    revision INTEGER NOT NULL,
    phase TEXT NOT NULL,
    bundle TEXT NOT NULL,
    state TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    owner TEXT NOT NULL,
    lease_until INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS runs_workspace ON runs(workspace, created_at);
CREATE UNIQUE INDEX IF NOT EXISTS runs_idempotency
    ON runs(workspace, idempotency_key) WHERE idempotency_key != '';
CREATE TABLE IF NOT EXISTS attempts (
    run_id TEXT NOT NULL,
    node TEXT NOT NULL,
    attempt INTEGER NOT NULL,
    record TEXT NOT NULL,
    finished INTEGER NOT NULL,
    PRIMARY KEY (run_id, node, attempt)
) STRICT;
CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL,
    at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    detail TEXT NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS events_run ON events(run_id, id);
"#;

/// The longest event detail kept, in bytes.
const MAX_EVENT_BYTES: usize = 4096;

fn storage(error: impl std::fmt::Display) -> Error {
    Error::Storage(error.to_string())
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(storage)
}

fn from_json<T: serde::de::DeserializeOwned>(text: &str) -> Result<T> {
    serde_json::from_str(text).map_err(storage)
}

const RUN_COLUMNS: &str =
    "id, workspace, name, revision, bundle, state, idempotency_key, created_at, updated_at";

fn run_from_row(row: &otto_storage::Row) -> otto_storage::Result<(Run, String, String)> {
    Ok((
        Run {
            id: row.get(0)?,
            workspace: row.get(1)?,
            name: row.get(2)?,
            revision: row.get(3)?,
            bundle: Bundle {
                document: crate::spec::Document {
                    api_version: String::new(),
                    kind: crate::spec::Kind::Workflow,
                    metadata: Default::default(),
                    spec: Default::default(),
                },
                refs: Default::default(),
            },
            state: RunState {
                run_id: String::new(),
                phase: crate::engine::RunPhase::Running,
                parameters: Default::default(),
                nodes: Default::default(),
                started_at_ms: 0,
                deadline_ms: None,
                main_phase: None,
                message: String::new(),
                stop_phase: None,
            },
            idempotency_key: row.get(6)?,
            created_at_ms: row.get(7)?,
            updated_at_ms: row.get(8)?,
        },
        row.get(4)?,
        row.get(5)?,
    ))
}

/// Decodes the JSON columns of a run row.
fn decode((mut run, bundle, state): (Run, String, String)) -> Result<Run> {
    run.bundle = from_json(&bundle)?;
    run.state = from_json(&state)?;
    Ok(run)
}

// SECTION: open

/// The SQLite run store. One connection behind a mutex; every operation is
/// one `BEGIN IMMEDIATE` transaction, so concurrent processes serialize on
/// the database lock (busy timeout 5 s).
pub struct SqliteStore {
    connection: Mutex<Connection>,
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_driver(&SqliteDriver, path)
    }

    /// Opens through `driver`, so tests can inject storage faults.
    pub fn open_with_driver(driver: &dyn SqlDriver, path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(storage)?;
        }
        let connection =
            Connection::open_with_driver(driver, path, OpenOptions::default()).map_err(storage)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(storage)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(storage)?;
        connection
            .pragma_update("journal_mode", "WAL")
            .map_err(storage)?;
        Self::initialize(connection)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::initialize(Connection::open_in_memory().map_err(storage)?)
    }

    /// Wraps a connection the process storage layer already opened (with
    /// its file permissions and driver), as the other stores do.
    pub fn from_connection(connection: Connection) -> Result<Self> {
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(storage)?;
        connection
            .pragma_update("journal_mode", "WAL")
            .map_err(storage)?;
        Self::initialize(connection)
    }

    fn initialize(connection: Connection) -> Result<Self> {
        let version: i64 = connection
            .query_row("PRAGMA user_version", (), |row| row.get(0))
            .map_err(storage)?;
        match version {
            0 => {
                let transaction = connection.unchecked_transaction().map_err(storage)?;
                transaction.execute_batch(SCHEMA).map_err(storage)?;
                transaction
                    .pragma_update("user_version", SCHEMA_VERSION)
                    .map_err(storage)?;
                transaction.commit().map_err(storage)?;
            }
            SCHEMA_VERSION => {}
            other => {
                return Err(Error::Storage(format!(
                    "workflow store schema {other} is newer than this Otto supports"
                )));
            }
        }
        Ok(Self {
            connection: Mutex::new(connection),
        })
    }

    /// Runs `body` in one immediate transaction. A body error rolls back.
    fn write<T>(&self, body: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| Error::Storage("workflow store lock poisoned".into()))?;
        let transaction = connection.unchecked_transaction().map_err(storage)?;
        let value = body(&transaction)?;
        transaction.commit().map_err(storage)?;
        Ok(value)
    }

    fn read<T>(&self, body: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| Error::Storage("workflow store lock poisoned".into()))?;
        body(&connection)
    }
}

fn load(connection: &Connection, id: &str) -> Result<Run> {
    let row = connection
        .query_row(
            &format!("SELECT {RUN_COLUMNS} FROM runs WHERE id = ?1"),
            params![id],
            run_from_row,
        )
        .optional()
        .map_err(storage)?
        .ok_or(Error::NotFound)?;
    decode(row)
}

// SECTION: runs

impl SqliteStore {
    fn submit_in(connection: &Connection, run: NewRun) -> Result<Submitted> {
        if !run.idempotency_key.is_empty() {
            let existing: Option<(String, String)> = connection
                .query_row(
                    "SELECT id, request_digest FROM runs \
                     WHERE workspace = ?1 AND idempotency_key = ?2",
                    params![run.workspace, run.idempotency_key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(storage)?;
            if let Some((id, digest)) = existing {
                if digest != run.request_digest {
                    return Err(Error::Conflict(
                        "the idempotency key was already used for a different request".into(),
                    ));
                }
                return Ok(Submitted::Existing(load(connection, &id)?));
            }
        }
        connection
            .execute(
                "INSERT INTO runs (id, workspace, name, revision, phase, bundle, state, \
                 idempotency_key, request_digest, owner, lease_until, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, '', 0, ?9, ?9)",
                params![
                    run.id,
                    run.workspace,
                    run.bundle.document.metadata.name,
                    run.state.phase.as_str(),
                    to_json(&run.bundle)?,
                    to_json(&run.state)?,
                    run.idempotency_key,
                    run.request_digest,
                    run.now_ms,
                ],
            )
            .map_err(storage)?;
        append_event(connection, &run.id, run.now_ms, "submitted", "")?;
        Ok(Submitted::Created(load(connection, &run.id)?))
    }

    fn update_in(
        connection: &Connection,
        id: &str,
        expected_revision: Option<i64>,
        now_ms: i64,
        change: Change<'_, bool>,
    ) -> Result<Run> {
        let mut run = load(connection, id)?;
        if let Some(expected) = expected_revision
            && expected != run.revision
        {
            return Err(Error::Conflict(format!(
                "the run is at revision {}, not {expected}",
                run.revision
            )));
        }
        let before = run.state.phase;
        if !change(&mut run)? {
            return Ok(run);
        }
        run.revision += 1;
        run.updated_at_ms = now_ms;
        connection
            .execute(
                "UPDATE runs SET revision = ?2, phase = ?3, state = ?4, updated_at = ?5 \
                 WHERE id = ?1",
                params![
                    id,
                    run.revision,
                    run.state.phase.as_str(),
                    to_json(&run.state)?,
                    now_ms
                ],
            )
            .map_err(storage)?;
        if run.state.phase != before {
            append_event(connection, id, now_ms, "phase", run.state.phase.as_str())?;
        }
        if run.state.phase.is_final() {
            connection
                .execute(
                    "UPDATE runs SET owner = '', lease_until = 0 WHERE id = ?1",
                    params![id],
                )
                .map_err(storage)?;
        }
        Ok(run)
    }
}

fn append_event(
    connection: &Connection,
    run_id: &str,
    now_ms: i64,
    kind: &str,
    detail: &str,
) -> Result<()> {
    let detail = crate::engine::bound(detail);
    let detail = if detail.len() > MAX_EVENT_BYTES {
        let mut end = MAX_EVENT_BYTES;
        while !detail.is_char_boundary(end) {
            end -= 1;
        }
        detail[..end].to_string()
    } else {
        detail
    };
    connection
        .execute(
            "INSERT INTO events (run_id, at, kind, detail) VALUES (?1, ?2, ?3, ?4)",
            params![run_id, now_ms, kind, detail],
        )
        .map_err(storage)?;
    Ok(())
}

// SECTION: leases

impl SqliteStore {
    fn claim_in(
        connection: &Connection,
        id: &str,
        owner: &str,
        now_ms: i64,
        lease_ms: i64,
    ) -> Result<()> {
        let (current, until, phase): (String, i64, String) = connection
            .query_row(
                "SELECT owner, lease_until, phase FROM runs WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(storage)?
            .ok_or(Error::NotFound)?;
        if matches!(phase.as_str(), "succeeded" | "failed" | "stopped") {
            return Err(Error::Conflict(format!("the run is {phase}")));
        }
        if !current.is_empty() && until > now_ms {
            return Err(Error::Owned);
        }
        connection
            .execute(
                "UPDATE runs SET owner = ?2, lease_until = ?3 WHERE id = ?1",
                params![id, owner, now_ms.saturating_add(lease_ms)],
            )
            .map_err(storage)?;
        if current != owner {
            let detail = if current.is_empty() {
                "claimed".to_string()
            } else {
                "taken over from an expired owner".to_string()
            };
            append_event(connection, id, now_ms, "owner", &detail)?;
        }
        Ok(())
    }
}

// SECTION: attempts

impl Store for SqliteStore {
    fn submit(&self, run: NewRun) -> Result<Submitted> {
        self.write(|c| Self::submit_in(c, run))
    }

    fn get(&self, id: &str) -> Result<Run> {
        self.read(|c| load(c, id))
    }

    fn list(&self, workspace: &str, limit: usize) -> Result<Vec<Run>> {
        self.read(|c| {
            let rows = c
                .prepare(&format!(
                    "SELECT {RUN_COLUMNS} FROM runs WHERE workspace = ?1 \
                     ORDER BY created_at DESC, id DESC LIMIT ?2"
                ))
                .map_err(storage)?
                .query_map(params![workspace, limit.min(1000) as i64], run_from_row)
                .map_err(storage)?
                .collect::<otto_storage::Result<Vec<_>>>()
                .map_err(storage)?;
            rows.into_iter().map(decode).collect()
        })
    }

    fn update(
        &self,
        id: &str,
        expected_revision: Option<i64>,
        now_ms: i64,
        change: Change<'_, bool>,
    ) -> Result<Run> {
        self.write(|c| Self::update_in(c, id, expected_revision, now_ms, change))
    }

    fn claim(&self, id: &str, owner: &str, now_ms: i64, lease_ms: i64) -> Result<()> {
        self.write(|c| Self::claim_in(c, id, owner, now_ms, lease_ms))
    }

    fn heartbeat(&self, id: &str, owner: &str, now_ms: i64, lease_ms: i64) -> Result<()> {
        self.write(|c| {
            let changed = c
                .execute(
                    "UPDATE runs SET lease_until = ?4 WHERE id = ?1 AND owner = ?2 AND lease_until > ?3",
                    params![id, owner, now_ms, now_ms.saturating_add(lease_ms)],
                )
                .map_err(storage)?;
            if changed == 0 {
                return Err(Error::Owned);
            }
            Ok(())
        })
    }

    fn release(&self, id: &str, owner: &str) -> Result<()> {
        self.write(|c| {
            c.execute(
                "UPDATE runs SET owner = '', lease_until = 0 WHERE id = ?1 AND owner = ?2",
                params![id, owner],
            )
            .map_err(storage)?;
            Ok(())
        })
    }

    fn orphaned(&self, workspace: &str, now_ms: i64) -> Result<Vec<String>> {
        self.read(|c| {
            c.prepare(
                "SELECT id FROM runs WHERE workspace = ?1 \
                 AND phase NOT IN ('succeeded', 'failed', 'stopped') \
                 AND (owner = '' OR lease_until <= ?2) ORDER BY created_at",
            )
            .map_err(storage)?
            .query_map(params![workspace, now_ms], |row| row.get(0))
            .map_err(storage)?
            .collect::<otto_storage::Result<Vec<String>>>()
            .map_err(storage)
        })
    }

    fn begin_attempt(&self, record: &AttemptRecord) -> Result<()> {
        self.write(|c| {
            c.execute(
                "INSERT OR IGNORE INTO attempts (run_id, node, attempt, record, finished) \
                 VALUES (?1, ?2, ?3, ?4, 0)",
                params![
                    record.run_id,
                    record.attempt.node,
                    i64::from(record.attempt.attempt),
                    to_json(record)?
                ],
            )
            .map_err(storage)?;
            Ok(())
        })
    }

    fn finish_attempt(
        &self,
        run_id: &str,
        node: &str,
        attempt: u32,
        outcome: &Outcome,
    ) -> Result<()> {
        self.write(|c| {
            let text: Option<String> = c
                .query_row(
                    "SELECT record FROM attempts WHERE run_id = ?1 AND node = ?2 AND attempt = ?3",
                    params![run_id, node, i64::from(attempt)],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            let Some(text) = text else {
                return Err(Error::NotFound);
            };
            let mut record: AttemptRecord = from_json(&text)?;
            record.outcome = Some(outcome.clone());
            c.execute(
                "UPDATE attempts SET record = ?4, finished = 1 \
                 WHERE run_id = ?1 AND node = ?2 AND attempt = ?3",
                params![run_id, node, i64::from(attempt), to_json(&record)?],
            )
            .map_err(storage)?;
            Ok(())
        })
    }

    fn open_attempts(&self, run_id: &str) -> Result<Vec<AttemptRecord>> {
        self.read(|c| {
            let texts = c
                .prepare("SELECT record FROM attempts WHERE run_id = ?1 AND finished = 0")
                .map_err(storage)?
                .query_map(params![run_id], |row| row.get::<String>(0))
                .map_err(storage)?
                .collect::<otto_storage::Result<Vec<_>>>()
                .map_err(storage)?;
            texts.iter().map(|t| from_json(t)).collect()
        })
    }

    fn finished_outcome(&self, run_id: &str, node: &str, attempt: u32) -> Result<Option<Outcome>> {
        self.read(|c| {
            let text: Option<String> = c
                .query_row(
                    "SELECT record FROM attempts \
                     WHERE run_id = ?1 AND node = ?2 AND attempt = ?3 AND finished = 1",
                    params![run_id, node, i64::from(attempt)],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            match text {
                Some(text) => Ok(from_json::<AttemptRecord>(&text)?.outcome),
                None => Ok(None),
            }
        })
    }

    fn event(&self, run_id: &str, now_ms: i64, kind: &str, detail: &str) -> Result<()> {
        self.write(|c| append_event(c, run_id, now_ms, kind, detail))
    }

    fn events(&self, run_id: &str, after: i64, limit: usize) -> Result<Vec<Event>> {
        self.read(|c| {
            c.prepare(
                "SELECT id, run_id, at, kind, detail FROM events \
                 WHERE run_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
            )
            .map_err(storage)?
            .query_map(params![run_id, after, limit.min(1000) as i64], |row| {
                Ok(Event {
                    id: row.get(0)?,
                    run_id: row.get(1)?,
                    at_ms: row.get(2)?,
                    kind: row.get(3)?,
                    detail: row.get(4)?,
                })
            })
            .map_err(storage)?
            .collect::<otto_storage::Result<Vec<_>>>()
            .map_err(storage)
        })
    }
}

#[cfg(test)]
mod tests;
