//! Durable, parent-owned goal state. Execution stops do not imply attainment.
//!
//! A goal is in exactly one [`Phase`]; each phase carries only the data valid
//! in it. The fields are private and every writer moves a goal between phases
//! through the transition methods in `transitions.rs`, so a combination that
//! [`Goal::is_valid`] rejects cannot be built or persisted. The serialized
//! form is the flat record in `wire.rs`.

mod transitions;
mod wire;

#[cfg(test)]
mod tests;

pub const GOAL_CUSTOM_TYPE: &str = "otto.goal";
pub const DEFAULT_RETRIES: u8 = 2;

const MAX_TEXT_LEN: usize = 2000;
const MAX_CRITERIA: usize = 12;
const MAX_ID_LEN: usize = 128;

/// Why a goal operation was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoalError {
    /// The current phase does not allow the transition, or a required note is
    /// missing, or a retry limit forbids it.
    Transition,
    /// The result would break a length or count bound, or a relation between
    /// the criteria and the phase.
    Invalid,
}

impl std::fmt::Display for GoalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Transition => "goal transition is not allowed in the current phase",
            Self::Invalid => "goal violates a length, count or phase bound",
        })
    }
}

impl std::error::Error for GoalError {}

fn bounded(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_TEXT_LEN
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_LEN
}

/// A non-empty, bounded explanation required by the Failed and Cancelled phases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note(String);

impl Note {
    /// An empty note is a missing requirement of the transition; a note over
    /// 2000 bytes breaks the length bound.
    pub fn new(text: String) -> Result<Self, GoalError> {
        if text.trim().is_empty() {
            Err(GoalError::Transition)
        } else if text.len() > MAX_TEXT_LEN {
            Err(GoalError::Invalid)
        } else {
            Ok(Self(text))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The child task ids a goal waits for: never empty, each id 1 to 128 bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingIds(Vec<String>);

impl WaitingIds {
    pub fn new(ids: Vec<String>) -> Result<Self, GoalError> {
        if ids.is_empty() {
            Err(GoalError::Transition)
        } else if !ids.iter().all(|id| valid_id(id)) {
            Err(GoalError::Invalid)
        } else {
            Ok(Self(ids))
        }
    }

    pub fn as_slice(&self) -> &[String] {
        &self.0
    }

    pub fn contains(&self, id: &str) -> bool {
        self.0.iter().any(|candidate| candidate == id)
    }
}

/// How an open goal is currently executing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenExecution {
    Ready,
    AwaitingUser,
    WaitingChildren(WaitingIds),
    Paused,
    Blocked,
    Interrupted,
    RetryExhausted,
    BudgetExhausted,
}

/// The lifecycle phase of a goal and the data valid in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Draft,
    /// `note` is the latest explanation of the execution state; it may be empty.
    Open {
        execution: OpenExecution,
        note: String,
    },
    /// One evidence reference per criterion; `note` keeps the last open note.
    Achieved {
        evidence: Vec<String>,
        note: String,
    },
    Failed {
        note: Note,
    },
    Cancelled {
        note: Note,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "wire::GoalRecord", into = "wire::GoalRecord")]
pub struct Goal {
    revision: u64,
    objective: String,
    criteria: Vec<String>,
    phase: Phase,
    max_retries: u8,
    retries: u8,
    child_ids: Vec<String>,
}

impl Goal {
    /// A first-revision draft with no criteria. The objective is not checked
    /// here; [`Goal::is_valid`] rejects it when the goal is persisted.
    pub fn draft(objective: String) -> Self {
        Self {
            revision: 1,
            objective,
            criteria: Vec::new(),
            phase: Phase::Draft,
            max_retries: DEFAULT_RETRIES,
            retries: 0,
            child_ids: Vec::new(),
        }
    }

    /// A draft with explicit revision, criteria and retry cap, checked against
    /// the length and count bounds.
    pub fn new_draft(
        revision: u64,
        objective: String,
        criteria: Vec<String>,
        max_retries: u8,
    ) -> Result<Self, GoalError> {
        let goal = Self {
            revision,
            objective,
            criteria,
            phase: Phase::Draft,
            max_retries,
            retries: 0,
            child_ids: Vec::new(),
        };
        goal.checked()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn objective(&self) -> &str {
        &self.objective
    }

    pub fn criteria(&self) -> &[String] {
        &self.criteria
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn max_retries(&self) -> u8 {
        self.max_retries
    }

    pub fn retries(&self) -> u8 {
        self.retries
    }

    pub fn child_ids(&self) -> &[String] {
        &self.child_ids
    }

    /// The execution of an open goal, or `None` in any other phase.
    pub fn open_execution(&self) -> Option<&OpenExecution> {
        match &self.phase {
            Phase::Open { execution, .. } => Some(execution),
            _ => None,
        }
    }

    /// The children an open goal waits for; empty in every other execution.
    pub fn waiting_children(&self) -> &[String] {
        match self.open_execution() {
            Some(OpenExecution::WaitingChildren(ids)) => ids.as_slice(),
            _ => &[],
        }
    }

    /// An open, ready goal: the agent must dispose of it before ending a turn.
    pub fn needs_disposition(&self) -> bool {
        matches!(self.open_execution(), Some(OpenExecution::Ready))
    }

    /// Length and count bounds, and the relations between the criteria and the
    /// phase: an open or achieved goal has criteria, and an achieved goal has
    /// one evidence entry per criterion. Relations between a phase and its own
    /// data (waiting ids, failure notes) hold by construction of the types.
    pub fn is_valid(&self) -> bool {
        self.revision > 0
            && bounded(&self.objective)
            && self.criteria.len() <= MAX_CRITERIA
            && self.criteria.iter().all(|text| bounded(text))
            && self.child_ids.iter().all(|id| valid_id(id))
            && self.retries <= self.max_retries
            && match &self.phase {
                Phase::Draft | Phase::Failed { .. } | Phase::Cancelled { .. } => true,
                Phase::Open { note, .. } => !self.criteria.is_empty() && note.len() <= MAX_TEXT_LEN,
                Phase::Achieved { evidence, note } => {
                    !self.criteria.is_empty()
                        && evidence.len() == self.criteria.len()
                        && evidence.iter().all(|text| bounded(text))
                        && note.len() <= MAX_TEXT_LEN
                }
            }
    }

    fn checked(self) -> Result<Self, GoalError> {
        if self.is_valid() {
            Ok(self)
        } else {
            Err(GoalError::Invalid)
        }
    }

    fn with_phase(&self, phase: Phase) -> Result<Self, GoalError> {
        Self {
            phase,
            ..self.clone()
        }
        .checked()
    }
}
