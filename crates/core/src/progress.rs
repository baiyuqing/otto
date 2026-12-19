//! The no-progress outcome of a turn: why a turn was judged to make no
//! progress.
//!
//! The guard that observes tool calls and detects a stall is in
//! `otto-turn-limits`. A stalled turn returns
//! [`super::AgentError::NoProgress`] with a [`Stall`].

use std::fmt;

/// Which limit a stalled turn hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StallKind {
    /// The same tool call, with the same arguments, repeated in a row.
    RepeatedCall,
    /// Tool results failed in a row.
    RepeatedFailure,
    /// A cycle of 2 to 8 calls whose calls and results repeat unchanged.
    RepeatedCycle,
}

impl StallKind {
    /// The stable name carried in machine-readable output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RepeatedCall => "repeated_call",
            Self::RepeatedFailure => "repeated_failure",
            Self::RepeatedCycle => "repeated_cycle",
        }
    }
}

/// Why a turn was judged to be making no progress.
///
/// Frontends show the `Display` text verbatim, so it names the tool and the
/// count instead of only classifying the stall.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stall {
    pub kind: StallKind,
    /// The tool of the last call.
    pub tool: String,
    /// Repeated calls, consecutive failures, or cycle repetitions.
    pub count: u32,
}

impl fmt::Display for Stall {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            StallKind::RepeatedCall => write!(
                formatter,
                "the same {} call repeated {} times in a row",
                self.tool, self.count
            ),
            StallKind::RepeatedFailure => write!(
                formatter,
                "{} tool calls in a row failed (last: {})",
                self.count, self.tool
            ),
            StallKind::RepeatedCycle => write!(
                formatter,
                "a tool-call cycle repeated {} times without progress (last: {})",
                self.count, self.tool
            ),
        }
    }
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
