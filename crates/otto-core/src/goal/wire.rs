//! The flat serialized form of a goal: the `otto.goal` session entry and the
//! model-visible snapshot. Field names and order are part of the format.

use serde::{Deserialize, Serialize};

use super::{Goal, GoalError, Note, OpenExecution, Phase, WaitingIds};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Draft,
    Open,
    Achieved,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Execution {
    Ready,
    AwaitingUser,
    WaitingChildren,
    Paused,
    Blocked,
    Interrupted,
    RetryExhausted,
    BudgetExhausted,
    Ended,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalRecord {
    revision: u64,
    objective: String,
    criteria: Vec<String>,
    status: Status,
    execution: Execution,
    max_retries: u8,
    retries: u8,
    note: String,
    evidence: Vec<String>,
    #[serde(default)]
    waiting_children: Vec<String>,
    #[serde(default)]
    child_ids: Vec<String>,
}

impl OpenExecution {
    fn wire(&self) -> (Execution, Vec<String>) {
        let plain = |execution| (execution, Vec::new());
        match self {
            Self::Ready => plain(Execution::Ready),
            Self::AwaitingUser => plain(Execution::AwaitingUser),
            Self::WaitingChildren(ids) => (Execution::WaitingChildren, ids.as_slice().to_vec()),
            Self::Paused => plain(Execution::Paused),
            Self::Blocked => plain(Execution::Blocked),
            Self::Interrupted => plain(Execution::Interrupted),
            Self::RetryExhausted => plain(Execution::RetryExhausted),
            Self::BudgetExhausted => plain(Execution::BudgetExhausted),
        }
    }
}

impl From<Goal> for GoalRecord {
    fn from(goal: Goal) -> Self {
        let (status, execution, note, evidence, waiting_children) = match goal.phase {
            Phase::Draft => (
                Status::Draft,
                Execution::AwaitingUser,
                String::new(),
                Vec::new(),
                Vec::new(),
            ),
            Phase::Open { execution, note } => {
                let (execution, waiting) = execution.wire();
                (Status::Open, execution, note, Vec::new(), waiting)
            }
            Phase::Achieved { evidence, note } => (
                Status::Achieved,
                Execution::Ended,
                note,
                evidence,
                Vec::new(),
            ),
            Phase::Failed { note } => (
                Status::Failed,
                Execution::Ended,
                note.as_str().to_owned(),
                Vec::new(),
                Vec::new(),
            ),
            Phase::Cancelled { note } => (
                Status::Cancelled,
                Execution::Ended,
                note.as_str().to_owned(),
                Vec::new(),
                Vec::new(),
            ),
        };
        Self {
            revision: goal.revision,
            objective: goal.objective,
            criteria: goal.criteria,
            status,
            execution,
            max_retries: goal.max_retries,
            retries: goal.retries,
            note,
            evidence,
            waiting_children,
            child_ids: goal.child_ids,
        }
    }
}

impl TryFrom<GoalRecord> for Goal {
    type Error = GoalError;

    fn try_from(record: GoalRecord) -> Result<Self, GoalError> {
        let GoalRecord {
            revision,
            objective,
            criteria,
            status,
            execution,
            max_retries,
            retries,
            note,
            evidence,
            waiting_children,
            child_ids,
        } = record;
        let no_waiting = waiting_children.is_empty();
        let phase = match (status, execution) {
            (Status::Draft, Execution::AwaitingUser)
                if no_waiting && evidence.is_empty() && note.is_empty() =>
            {
                Phase::Draft
            }
            (Status::Open, Execution::WaitingChildren) if evidence.is_empty() => Phase::Open {
                execution: OpenExecution::WaitingChildren(WaitingIds::new(waiting_children)?),
                note,
            },
            (Status::Open, open) if no_waiting && evidence.is_empty() => {
                let execution = match open {
                    Execution::Ready => OpenExecution::Ready,
                    Execution::AwaitingUser => OpenExecution::AwaitingUser,
                    Execution::Paused => OpenExecution::Paused,
                    Execution::Blocked => OpenExecution::Blocked,
                    Execution::Interrupted => OpenExecution::Interrupted,
                    Execution::RetryExhausted => OpenExecution::RetryExhausted,
                    Execution::BudgetExhausted => OpenExecution::BudgetExhausted,
                    Execution::WaitingChildren | Execution::Ended => {
                        return Err(GoalError::Invalid);
                    }
                };
                Phase::Open { execution, note }
            }
            (Status::Achieved, Execution::Ended) if no_waiting => {
                Phase::Achieved { evidence, note }
            }
            (Status::Failed, Execution::Ended) if no_waiting && evidence.is_empty() => {
                Phase::Failed {
                    note: Note::new(note)?,
                }
            }
            (Status::Cancelled, Execution::Ended) if no_waiting && evidence.is_empty() => {
                Phase::Cancelled {
                    note: Note::new(note)?,
                }
            }
            _ => return Err(GoalError::Invalid),
        };
        Goal {
            revision,
            objective,
            criteria,
            phase,
            max_retries,
            retries,
            child_ids,
        }
        .checked()
    }
}
