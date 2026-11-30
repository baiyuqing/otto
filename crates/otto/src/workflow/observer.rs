//! Read-only projections of persisted workflow state for workspace observers.
//!
//! No store is initialized: absent databases return defaults, while invalid,
//! inaccessible or incompatible databases return errors. Status strings are
//! copied from storage, never inferred from steps or attempts.
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub running: usize,
    pub waiting: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub runs: Vec<RunSummary>,
    pub selected: Option<RunDetail>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: String,
    pub workflow: String,
    pub status: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDetail {
    pub summary: RunSummary,
    pub steps: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub needs: Vec<String>,
    pub agent: String,
    pub status: String,
    pub attempt: u32,
    pub error: String,
    pub elapsed_secs: Option<u64>,
}

/// Return the newest 100 workspace run headers and an optional selected run.
/// Without an explicit selection, select the newest run; an unknown or foreign
/// selection returns no detail. Detail is limited to 256 steps, with 2,048
/// characters of diagnostic text per step. Oversized structural fields fail
/// rather than silently changing identities or dependency edges.
pub fn snapshot(db: &Path, workspace: &str, selected: Option<&str>) -> Result<Snapshot, String> {
    super::observer_projection::snapshot(db, workspace, selected)
}

/// Count persisted `running` and `waiting` run headers across this workspace.
/// Other statuses (including `canceling`) do not contribute to either count.
pub fn activity(db: &Path, workspace: &str) -> Result<Activity, String> {
    super::observer_projection::activity(db, workspace)
}
