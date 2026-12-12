//! Approval schema DDL and initialization.

use super::*;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS approval_modes (
 workspace TEXT NOT NULL, session_id TEXT NOT NULL,
 mode TEXT NOT NULL CHECK(mode IN ('manual','auto','yolo')),
 PRIMARY KEY(workspace,session_id)
) STRICT;
CREATE TABLE IF NOT EXISTS approval_settings (
 workspace TEXT NOT NULL, session_id TEXT NOT NULL, policy TEXT NOT NULL,
 reviewer TEXT NOT NULL, revision INTEGER NOT NULL CHECK(revision>0),
 PRIMARY KEY(workspace,session_id)
) STRICT;
CREATE TABLE IF NOT EXISTS approval_review_contexts (
 workspace TEXT NOT NULL, session_id TEXT NOT NULL,
 evidence_digest TEXT NOT NULL, policy_digest TEXT NOT NULL,
 PRIMARY KEY(workspace,session_id)
) STRICT;
CREATE TABLE IF NOT EXISTS approval_managed_policy (
 workspace TEXT PRIMARY KEY, body TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS approval_review_leases (
 approval_id TEXT PRIMARY KEY REFERENCES approvals(id), owner TEXT NOT NULL,
 pid INTEGER NOT NULL, started TEXT NOT NULL, expires_at INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS approval_review_denials (
 workspace TEXT NOT NULL, session_id TEXT NOT NULL, task_id TEXT NOT NULL,
 run_id TEXT NOT NULL, evidence_digest TEXT NOT NULL, denials INTEGER NOT NULL,
 PRIMARY KEY(workspace,session_id,task_id,run_id,evidence_digest)
) STRICT;
CREATE TABLE IF NOT EXISTS approvals (
 id TEXT PRIMARY KEY, subject_key TEXT NOT NULL UNIQUE,
 workspace TEXT NOT NULL, session_id TEXT NOT NULL,
 state TEXT NOT NULL, body TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS approval_events (
 sequence INTEGER PRIMARY KEY AUTOINCREMENT,
 approval_id TEXT NOT NULL, workspace TEXT NOT NULL,
 session_id TEXT NOT NULL, body TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS approval_claims (
 approval_id TEXT PRIMARY KEY REFERENCES approvals(id), owner TEXT NOT NULL,
 pid INTEGER NOT NULL, started TEXT NOT NULL, recovery TEXT NOT NULL DEFAULT 'domain'
) STRICT;
CREATE TABLE IF NOT EXISTS approval_visibility (
 approval_id TEXT NOT NULL REFERENCES approvals(id), workspace TEXT NOT NULL,
 session_id TEXT NOT NULL, PRIMARY KEY(approval_id,workspace,session_id)
) STRICT;
CREATE INDEX IF NOT EXISTS approvals_scope ON approvals(workspace, session_id, state);
";

pub(super) fn initialize(connection: &mut Connection) -> Result<()> {
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(storage_error)?;
    let tx = connection.transaction().map_err(storage_error)?;
    initialize_tx(&tx)?;
    tx.commit().map_err(storage_error)
}
pub(super) fn initialize_tx(tx: &Transaction<'_>) -> Result<()> {
    let version: i64 = tx
        .query_row("PRAGMA user_version", (), |row| row.get(0))
        .map_err(storage_error)?;
    if !matches!(version, 0 | 4) {
        return Err(Error::Invalid("unsupported approval database version"));
    }
    tx.execute_batch(SCHEMA).map_err(storage_error)?;
    tx.execute_batch("PRAGMA user_version=4")
        .map_err(storage_error)?;
    Ok(())
}
