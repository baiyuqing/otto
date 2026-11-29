//! The failure of one ordinary provider attempt.

use super::AgentError;

/// Why one ordinary provider attempt produced no response.
pub(super) struct AttemptFailure {
    pub error: AgentError,
    /// Whether output may have reached the user. An overflow is not retried
    /// when it did.
    pub visible_output: bool,
}

impl AttemptFailure {
    /// A failure before the provider could have produced output.
    pub(super) fn before_output(error: AgentError) -> Self {
        Self {
            error,
            visible_output: false,
        }
    }

    /// A failure after the provider call, which is treated as having produced
    /// output so that no retry replaces it.
    pub(super) fn after_output(error: AgentError) -> Self {
        Self {
            error,
            visible_output: true,
        }
    }
}
