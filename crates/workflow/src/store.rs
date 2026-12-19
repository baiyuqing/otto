//! The run store port. [`crate::sqlite`] implements it.
//!
//! Every method is one transaction. A run row carries a `revision` that
//! every change increments, so callers can make conditional changes
//! (`expected_revision`) and an owner lease, so exactly one live process
//! drives a run and a dead process's runs can be taken over.

use crate::engine::{Attempt, Outcome, RunState};
use crate::validate::Bundle;
use otto_core::model::RetrySafety;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    NotFound,
    /// A conditional change lost: the revision moved, the idempotency key
    /// was used for a different request, or the transition does not apply.
    Conflict(String),
    /// Another live process owns the run.
    Owned,
    Storage(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "workflow run not found"),
            Self::Conflict(why) => write!(f, "conflict: {why}"),
            Self::Owned => write!(f, "the run is driven by another live Otto process"),
            Self::Storage(why) => write!(f, "workflow store error: {why}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// One stored run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub workspace: String,
    pub name: String,
    pub revision: i64,
    pub bundle: Bundle,
    pub state: RunState,
    /// The submit request's idempotency key; empty when none was given.
    pub idempotency_key: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A submit request, already validated.
pub struct NewRun {
    pub id: String,
    pub workspace: String,
    pub idempotency_key: String,
    /// The digest of the request (definition and parameters): a repeated
    /// key with a different digest is a conflict.
    pub request_digest: String,
    pub bundle: Bundle,
    pub state: RunState,
    pub now_ms: i64,
}

/// How a submit ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Submitted {
    Created(Run),
    /// The key was already used for the same request: the original run.
    Existing(Run),
}

impl Submitted {
    pub fn run(&self) -> &Run {
        match self {
            Self::Created(run) | Self::Existing(run) => run,
        }
    }
}

/// The durable journal entry of one attempt, written before the effect
/// starts and completed after it ends. Recovery reads it to decide whether
/// an attempt may be replayed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttemptRecord {
    pub run_id: String,
    pub attempt: Attempt,
    pub safety: RetrySafety,
    /// `None` while the attempt runs (or ran when a process died).
    pub outcome: Option<Outcome>,
    pub started_at_ms: i64,
}

/// A change inside one transaction: gets the current run, may mutate it,
/// and returns a value. Returning an error rolls the change back.
pub type Change<'a, T> = &'a mut dyn FnMut(&mut Run) -> Result<T>;

pub trait Store: Send + Sync {
    /// Stores a new run, or returns the run an earlier submit with the
    /// same `(workspace, idempotency_key)` created.
    fn submit(&self, run: NewRun) -> Result<Submitted>;

    fn get(&self, id: &str) -> Result<Run>;

    /// The newest runs of `workspace`, newest first.
    fn list(&self, workspace: &str, limit: usize) -> Result<Vec<Run>>;

    /// Applies `change` to the run in one transaction and increments its
    /// revision when the state changed. `expected_revision` makes the
    /// change conditional.
    fn update(
        &self,
        id: &str,
        expected_revision: Option<i64>,
        now_ms: i64,
        change: Change<'_, bool>,
    ) -> Result<Run>;

    /// Takes a run's lease. Fails with [`Error::Owned`] while any lease is live.
    fn claim(&self, id: &str, owner: &str, now_ms: i64, lease_ms: i64) -> Result<()>;

    /// Renews this run's lease only if the owner still holds it and it has not expired.
    fn heartbeat(&self, id: &str, owner: &str, now_ms: i64, lease_ms: i64) -> Result<()>;

    /// Gives up the lease of a run.
    fn release(&self, id: &str, owner: &str) -> Result<()>;

    /// Non-final runs of `workspace` that no live owner holds.
    fn orphaned(&self, workspace: &str, now_ms: i64) -> Result<Vec<String>>;

    /// Journals an attempt before its effect starts. Idempotent for the
    /// same `(run, node, attempt)`.
    fn begin_attempt(&self, record: &AttemptRecord) -> Result<()>;

    /// Records the end of an attempt.
    fn finish_attempt(
        &self,
        run_id: &str,
        node: &str,
        attempt: u32,
        outcome: &Outcome,
    ) -> Result<()>;

    /// Attempts of a run without an outcome.
    fn open_attempts(&self, run_id: &str) -> Result<Vec<AttemptRecord>>;

    /// The recorded outcome of a finished attempt, if any.
    fn finished_outcome(&self, run_id: &str, node: &str, attempt: u32) -> Result<Option<Outcome>>;

    /// An append-only event of a run, for audit and observers.
    fn event(&self, run_id: &str, now_ms: i64, kind: &str, detail: &str) -> Result<()>;

    /// The events of a run after `after` (an event id), oldest first.
    fn events(&self, run_id: &str, after: i64, limit: usize) -> Result<Vec<Event>>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    pub run_id: String,
    pub at_ms: i64,
    pub kind: String,
    pub detail: String,
}

#[cfg(test)]
mod tests;
