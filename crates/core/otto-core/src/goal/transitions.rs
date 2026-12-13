//! Phase transitions. Each method checks the precondition on the current
//! phase, builds the next goal and validates it; the receiver is unchanged so
//! the caller can compare-and-set the old value against the new one.

use super::{Goal, GoalError, Note, OpenExecution, Phase, WaitingIds, valid_id};

impl Goal {
    /// The goal with revision + 1, or `None` when the revision is exhausted.
    pub fn bump_revision(&self) -> Option<Self> {
        Some(Self {
            revision: self.revision.checked_add(1)?,
            ..self.clone()
        })
    }

    fn open_note(&self) -> Option<&str> {
        match &self.phase {
            Phase::Open { note, .. } => Some(note),
            _ => None,
        }
    }

    fn open(&self, execution: OpenExecution, note: String) -> Result<Self, GoalError> {
        self.with_phase(Phase::Open { execution, note })
    }

    fn require_ready(&self) -> Result<&str, GoalError> {
        match (&self.phase, self.needs_disposition()) {
            (Phase::Open { note, .. }, true) => Ok(note),
            _ => Err(GoalError::Transition),
        }
    }

    /// Draft to open and ready. `criteria` replaces the draft criteria when given.
    pub fn activate(&self, criteria: Option<Vec<String>>) -> Result<Self, GoalError> {
        if self.phase != Phase::Draft {
            return Err(GoalError::Transition);
        }
        let mut next = self.clone();
        if let Some(criteria) = criteria {
            next.criteria = criteria;
        }
        next.with_phase(Phase::Open {
            execution: OpenExecution::Ready,
            note: String::new(),
        })
    }

    /// Open and ready to achieved, with one evidence reference per criterion.
    pub fn achieve(&self, evidence: Vec<String>) -> Result<Self, GoalError> {
        let note = self.require_ready()?.to_owned();
        self.with_phase(Phase::Achieved { evidence, note })
    }

    /// Open and ready to blocked.
    pub fn block(&self, note: String) -> Result<Self, GoalError> {
        self.require_ready()?;
        let note = Note::new(note)?;
        self.open(OpenExecution::Blocked, note.as_str().to_owned())
    }

    /// Open (ready, blocked or interrupted) at the retry cap to retry exhausted.
    pub fn retry_exhausted(&self, note: String) -> Result<Self, GoalError> {
        let retriable = matches!(
            self.open_execution(),
            Some(OpenExecution::Ready | OpenExecution::Blocked | OpenExecution::Interrupted)
        );
        if !retriable || self.retries != self.max_retries {
            return Err(GoalError::Transition);
        }
        let note = Note::new(note)?;
        self.open(OpenExecution::RetryExhausted, note.as_str().to_owned())
    }

    /// Open and ready to awaiting the user.
    pub fn await_user(&self, note: String) -> Result<Self, GoalError> {
        self.require_ready()?;
        let note = Note::new(note)?;
        self.open(OpenExecution::AwaitingUser, note.as_str().to_owned())
    }

    /// Open and ready to failed.
    pub fn fail(&self, note: String) -> Result<Self, GoalError> {
        self.require_ready()?;
        self.with_phase(Phase::Failed {
            note: Note::new(note)?,
        })
    }

    /// Blocked or interrupted to ready with a new note, consuming one retry; at
    /// the retry cap the goal becomes retry exhausted and keeps its note.
    pub fn retry(&self, note: String) -> Result<Self, GoalError> {
        let previous = match self.open_execution() {
            Some(OpenExecution::Blocked | OpenExecution::Interrupted) => {
                self.open_note().unwrap_or_default()
            }
            _ => return Err(GoalError::Transition),
        };
        if self.retries == self.max_retries {
            return self.open(OpenExecution::RetryExhausted, previous.to_owned());
        }
        let note = Note::new(note)?;
        if note.as_str() == previous {
            return Err(GoalError::Transition);
        }
        let mut next = self.clone();
        next.retries += 1;
        next.open(OpenExecution::Ready, note.as_str().to_owned())
    }

    /// Any open execution except paused to paused.
    pub fn pause(&self, note: String) -> Result<Self, GoalError> {
        match self.open_execution() {
            Some(OpenExecution::Paused) | None => Err(GoalError::Transition),
            Some(_) => self.open(OpenExecution::Paused, note),
        }
    }

    /// Draft or open to cancelled; an empty note becomes a default text.
    pub fn cancel(&self, note: String) -> Result<Self, GoalError> {
        if !matches!(self.phase, Phase::Draft | Phase::Open { .. }) {
            return Err(GoalError::Transition);
        }
        let note = if note.is_empty() {
            "Cancelled at user request".to_owned()
        } else {
            note
        };
        self.with_phase(Phase::Cancelled {
            note: Note::new(note)?,
        })
    }

    /// Any open execution except ready to ready.
    pub fn resume(&self, note: String) -> Result<Self, GoalError> {
        match self.open_execution() {
            Some(OpenExecution::Ready) | None => Err(GoalError::Transition),
            Some(_) => self.open(OpenExecution::Ready, note),
        }
    }

    /// Open and ready to waiting for the given children.
    pub fn wait_for_children(&self, ids: Vec<String>) -> Result<Self, GoalError> {
        let note = self.require_ready()?.to_owned();
        self.open(OpenExecution::WaitingChildren(WaitingIds::new(ids)?), note)
    }

    /// Waiting for children to ready, keeping the note.
    pub fn wake(&self) -> Result<Self, GoalError> {
        match self.open_execution() {
            Some(OpenExecution::WaitingChildren(_)) => {
                let note = self.open_note().unwrap_or_default().to_owned();
                self.open(OpenExecution::Ready, note)
            }
            _ => Err(GoalError::Transition),
        }
    }

    /// Open and ready to interrupted, recording why.
    pub fn interrupt(&self, note: String) -> Result<Self, GoalError> {
        self.require_ready()?;
        self.open(OpenExecution::Interrupted, note)
    }

    /// Open and ready to budget exhausted.
    pub fn exhaust_budget(&self) -> Result<Self, GoalError> {
        self.require_ready()?;
        self.open(
            OpenExecution::BudgetExhausted,
            "Execution budget exhausted.".into(),
        )
    }

    /// Open and ready to paused after the user cancelled the operation.
    pub fn stop_after_cancellation(&self) -> Result<Self, GoalError> {
        self.require_ready()?;
        self.open(OpenExecution::Paused, "Execution was stopped.".into())
    }

    /// Records a child task id on an open, ready goal; a known id is a no-op.
    pub fn link_child(&self, id: String) -> Result<Self, GoalError> {
        self.require_ready()?;
        if !valid_id(&id) {
            return Err(GoalError::Invalid);
        }
        let mut next = self.clone();
        if !next.child_ids.contains(&id) {
            next.child_ids.push(id);
        }
        next.checked()
    }
}
