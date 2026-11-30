//! Read-only projections of persisted workflow state for workspace observers.
//!
//! No store is initialized: absent databases return defaults, while invalid,
//! inaccessible or incompatible databases return errors. Status strings and
//! step kinds are copied from storage, never inferred from steps or attempts.
//! Durations are whole seconds computed at read time from stored timestamps.
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Newest-first run headers of one workspace plus workspace-wide counts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunList {
    pub runs: Vec<RunSummary>,
    /// Number of persisted runs with status `running` in the whole workspace.
    pub running: usize,
    /// Number of persisted runs with status `waiting` in the whole workspace.
    pub waiting: usize,
    /// True when the workspace has more runs than `runs` holds.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: String,
    pub workflow: String,
    pub status: String,
    /// RFC 3339 timestamp as stored.
    pub created_at: String,
    /// For `succeeded`, `failed` and `canceled`: `updated_at - created_at`.
    /// For any other status: now minus `created_at`. Never negative.
    pub elapsed_secs: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDetail {
    pub summary: RunSummary,
    pub model: String,
    pub forked_from_run_id: Option<String>,
    /// The first 512 characters of the run input.
    pub input: String,
    /// True when the stored input is longer than 512 characters.
    pub input_truncated: bool,
    pub steps: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    /// The stored step kind (`agent`, `approval` or `handoff`).
    pub kind: String,
    pub needs: Vec<String>,
    pub agent: String,
    pub status: String,
    pub attempt: u32,
    pub error: String,
    /// Start of the current attempt, or creation of the approval request.
    pub started_at: Option<String>,
    /// End of the current attempt, or the response to the approval request.
    pub finished_at: Option<String>,
    /// `finished_at - started_at` when both exist; now minus `started_at` when
    /// only the start exists and the step status is `running` or `waiting`;
    /// otherwise `None`. Never negative.
    pub elapsed_secs: Option<u64>,
    /// True when the step result was reused from another run.
    pub reused: bool,
}

/// Return the newest run headers of `workspace` (at most `limit`; the caller
/// guarantees `limit <= 100`), the counts of `running` and `waiting` runs over
/// the whole workspace, and whether older runs exist beyond `limit`. A `limit`
/// of 0 returns no headers and the real counts. Text fields are bounded to 256
/// characters; an oversized or unparsable stored value fails the read rather
/// than being truncated.
pub fn runs(db: &Path, workspace: &str, limit: usize) -> Result<RunList, String> {
    super::observer_projection::runs(db, workspace, limit)
}

/// Return one run of `workspace` with its step graph, or `Ok(None)` when the
/// run is absent or owned by another workspace. Detail is limited to 256 steps,
/// with 2,048 characters of diagnostic text per step and 512 characters of run
/// input. Oversized structural fields fail rather than silently changing
/// identities or dependency edges.
pub fn run(db: &Path, workspace: &str, id: &str) -> Result<Option<RunDetail>, String> {
    super::observer_projection::run(db, workspace, id)
}
