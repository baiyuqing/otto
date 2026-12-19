//! The pure run engine.
//!
//! A run is a tree of [`Node`]s, one per template invocation. The engine
//! never performs I/O: [`advance`] reads a [`RunState`] and the definition
//! [`Bundle`] and returns the [`Command`]s to execute, mutating the state
//! in place; [`apply`] folds an execution [`Outcome`] back in. The driver
//! persists the state after every call, in one transaction, so a crash
//! between two calls loses nothing that was not also never executed.

use crate::expr::{self, TaskResult, TaskView};
use crate::spec::{Call, RetryPolicy, RetryStrategy, Template};
use crate::template;
use crate::validate::{Bundle, Scope};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// SECTION: types

/// The status of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunPhase {
    /// Steps are running or ready.
    Running,
    /// Waiting for a suspend decision; nothing else can progress.
    Waiting,
    /// Stopped for a human decision on an interrupted attempt.
    Paused,
    /// A stop was requested; running attempts are being canceled.
    Stopping,
    Succeeded,
    Failed,
    Stopped,
}

impl RunPhase {
    pub fn is_final(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Stopped)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Paused => "paused",
            Self::Stopping => "stopping",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}

/// The status of one node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodePhase {
    Pending,
    Running,
    /// A leaf attempt failed and its retry is scheduled.
    Retrying,
    /// A suspend node waits for its decision or duration.
    Waiting,
    /// An attempt's effect is unknown and it cannot be replayed safely.
    Interrupted,
    Succeeded,
    Failed,
    /// Failed by a timeout, lost process or transport error.
    Errored,
    /// `when` was false or a dependency rule excluded it.
    Skipped,
    /// Never ran because the run stopped or failed fast first.
    Omitted,
}

impl NodePhase {
    pub fn is_final(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Errored | Self::Skipped | Self::Omitted
        )
    }

    fn result(self) -> Option<TaskResult> {
        Some(match self {
            Self::Succeeded => TaskResult::Succeeded,
            Self::Failed => TaskResult::Failed,
            Self::Errored => TaskResult::Errored,
            Self::Skipped => TaskResult::Skipped,
            Self::Omitted => TaskResult::Omitted,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Dag,
    Steps,
    /// The fan-out of one `withItems`/`withParam` child: one child per item.
    Expand,
    Agent,
    Tool,
    Suspend,
}

/// One template invocation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    /// Stable id: the parent's id, `.`, and the child name (and `(i)` for
    /// item i). The root is `main` and the exit handler `onExit`.
    pub id: String,
    /// The child name in the parent (`tasks.<name>` / `steps.<name>`).
    pub name: String,
    pub parent: Option<String>,
    pub scope: Scope,
    pub template: String,
    pub kind: NodeKind,
    pub phase: NodePhase,
    pub inputs: BTreeMap<String, String>,
    /// Ids of children in creation order.
    #[serde(default)]
    pub children: Vec<String>,
    /// For `steps`: the index of the group in progress.
    #[serde(default)]
    pub group: usize,
    /// Attempts started, for leaves.
    #[serde(default)]
    pub attempts: u32,
    /// When a scheduled retry or a suspend duration is due, in ms.
    #[serde(default)]
    pub due_at_ms: Option<i64>,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
    #[serde(default)]
    pub message: String,
    /// Whether a failure of this node is handled (continueOn.failed, or a
    /// sibling `depends` reads its failure), so it does not fail its parent.
    #[serde(default)]
    pub failure_handled: bool,
    /// For an `Expand` node: its items, fixed when it is created.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<serde_json::Value>,
    /// For an `Expand` child: its item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<serde_json::Value>,
}

/// The persisted state of a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunState {
    pub run_id: String,
    pub phase: RunPhase,
    pub parameters: BTreeMap<String, String>,
    pub nodes: BTreeMap<String, Node>,
    pub started_at_ms: i64,
    #[serde(default)]
    pub deadline_ms: Option<i64>,
    /// The entrypoint's final phase once known; the exit handler sees it.
    #[serde(default)]
    pub main_phase: Option<NodePhase>,
    #[serde(default)]
    pub message: String,
    /// The final phase a `Stopping` run ends in: `Stopped` for a stop
    /// request, `Failed` for an exceeded deadline.
    #[serde(default)]
    pub stop_phase: Option<RunPhase>,
}

pub const ROOT: &str = "main";
pub const EXIT: &str = "onExit";

/// Work for the driver.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Start one leaf attempt. `idempotency_key` is stable for this
    /// attempt across a crash and a replay.
    Start(Attempt),
    /// A suspend node waits for a decision; publish its gate.
    Gate { node: String, prompt: String },
    /// Cancel the running attempt of a node.
    Cancel { node: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attempt {
    pub node: String,
    pub attempt: u32,
    pub idempotency_key: String,
    pub work: Work,
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Work {
    Agent {
        agent: String,
        model: String,
        prompt: String,
    },
    Tool {
        name: String,
        arguments: serde_json::Value,
    },
}

/// How an attempt ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum Outcome {
    Succeeded {
        result: String,
    },
    /// The step ran and reported failure.
    Failed {
        message: String,
    },
    /// Timeout, transport or process error. `transient` failures (timeouts,
    /// connection errors, 429, 5xx) are retried under `OnTransientError`.
    Errored {
        message: String,
        transient: bool,
    },
    /// The attempt stopped with an unknown effect and must not be replayed
    /// automatically.
    Interrupted {
        message: String,
    },
}

/// A human decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Resume a suspend node with success.
    Approve,
    /// Fail a suspend node.
    Reject,
    /// Run an interrupted node again (with a new attempt and key).
    Retry,
    /// Mark an interrupted node succeeded with an empty result.
    Skip,
    /// Mark an interrupted node failed.
    Fail,
}

mod advance;
pub use advance::*;
mod containers;
use containers::*;
mod spawn;
use spawn::*;
mod apply;
pub use apply::*;
mod context;
pub use context::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod unit_tests;
