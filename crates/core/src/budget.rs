//! The turn-limit outcome and pause contract: which limit a stopped turn
//! reached, and the handle through which a tool marks the holder as waiting
//! for a user decision.
//!
//! The policy that counts tokens, provider steps and active time and decides
//! when a turn must stop is in `otto-turn-limits`. A turn that it stops
//! returns [`super::AgentError::BudgetExceeded`] with an [`Exceeded`] and
//! stays usable.

use std::fmt;
use std::num::NonZeroU64;
use std::sync::Arc;

/// Which quantity a stopped turn exhausted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BudgetKind {
    Tokens,
    Steps,
    Duration,
}

impl BudgetKind {
    /// The stable name carried in the log record's `limit` field.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tokens => "tokens",
            Self::Steps => "steps",
            Self::Duration => "duration",
        }
    }

    /// The configuration key that sets the limit.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Tokens => "[agent.budget].max_tokens",
            Self::Steps => "[agent.budget].max_steps",
            Self::Duration => "[agent.budget].max_duration",
        }
    }
}

/// A limit a holder reached: which one, its value and the amount used. For
/// [`BudgetKind::Duration`] both are seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exceeded {
    pub kind: BudgetKind,
    pub limit: NonZeroU64,
    pub used: u64,
}

impl fmt::Display for Exceeded {
    /// Frontends show this text verbatim, so it names the key to change.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unit = match self.kind {
            BudgetKind::Tokens => "tokens",
            BudgetKind::Steps => "provider steps",
            BudgetKind::Duration => {
                return write!(
                    formatter,
                    "{} of {} seconds of active time used by this root turn ({})",
                    self.used,
                    self.limit,
                    self.kind.key()
                );
            }
        };
        write!(
            formatter,
            "{} of {} {unit} used in this turn ({})",
            self.used,
            self.limit,
            self.kind.key()
        )
    }
}

/// The control a holder offers to the tools of its run. `otto-turn-limits`
/// implements it for the holder it counts on the active-time clock. Both
/// methods are called by [`HolderHandle`] and [`UserPause`] only.
pub trait HolderControl: Send + Sync + fmt::Debug {
    /// The holder starts waiting for a user decision. Nothing is counted for
    /// a holder that has ended.
    fn begin_pause(&self);
    /// One pause of the holder ended.
    fn end_pause(&self);
}

/// A clonable reference to a holder that cannot end it. The tools of the run
/// reach it through [`crate::operation::OperationControl::holder`].
#[derive(Debug, Clone)]
pub struct HolderHandle(Arc<dyn HolderControl>);

impl HolderHandle {
    pub fn new(control: Arc<dyn HolderControl>) -> Self {
        Self(control)
    }

    /// Marks the holder as waiting for a user decision until the returned
    /// guard is dropped. A holder counts as waiting once, however many pauses
    /// it holds at the same time (two tool calls of one batch can both wait).
    pub fn pause_for_user(&self) -> UserPause {
        self.0.begin_pause();
        UserPause(Arc::clone(&self.0))
    }
}

/// A holder waiting for a user decision. Dropping it ends the wait.
#[derive(Debug)]
pub struct UserPause(Arc<dyn HolderControl>);

impl Drop for UserPause {
    fn drop(&mut self) {
        self.0.end_pause();
    }
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
