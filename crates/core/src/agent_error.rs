//! The error a turn returns.
//!
//! [`AgentError`] is what the agent loop's `run` returns and what the
//! `AgentError` event reports. The two always agree. It lives next to the
//! provider and session errors it wraps. The `Redactor` in `otto-redact`
//! rewrites it.

use crate::provider::ProviderError;
use crate::session_error::SessionError;

/// Why a turn stopped early.
///
/// Frontends surface the `Display` text of each variant verbatim.
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    #[error("user text is required")]
    EmptyUserText,
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error("persist {kind}: {source}")]
    Persist {
        /// What the agent was trying to store, for example `user message`.
        kind: String,
        source: SessionError,
    },
    #[error("generate operation id: {message}")]
    OperationIdentity { message: String },
    #[error("invalid provider response: {0}")]
    InvalidResponse(String),
    /// Provider input could not be made safe without changing an opaque or
    /// structural field. This message is deliberately payload-free.
    #[error("provider request blocked by the secret guard")]
    ProviderEgressSecret,
    /// There was no safe historic prefix to summarize. A successful no-op for a
    /// manual compaction.
    #[error("nothing to compact")]
    NothingToCompact,
    /// The turn was making no progress: the model kept issuing the same tool
    /// call, or kept failing. See [`super::progress`].
    #[error("no progress: {0}")]
    NoProgress(crate::progress::Stall),
    /// The turn used the tokens or provider steps `[agent.budget]` allows. The
    /// text names the key to change. See [`super::budget`].
    #[error("budget exceeded: {0}")]
    BudgetExceeded(crate::budget::Exceeded),
    #[error("tool-call limit reached ({0}); remaining calls were not started")]
    ToolCallLimit(usize),
    /// The messages that must stay verbatim already exceed the retained budget.
    #[error("current turn exceeds the retained input budget")]
    CurrentTurnTooLarge,
    /// The summary request or its response failed validation. The cause is
    /// appended to the message.
    #[error("invalid compaction summary{}", detail(.0))]
    InvalidCompactionSummary(String),
    /// A compaction step failed at a boundary the agent does not own: the
    /// selection, the provider call, or the durable append. The cause is
    /// appended to the message.
    #[error("{message}{}", detail(.cause))]
    CompactionBoundary { message: String, cause: String },
    /// An automatic compaction path gave up. `message` is one of the
    /// `agent::overflow` constants and is shown to the user as is.
    #[error("{message}")]
    AutomaticDispatch {
        message: String,
        causes: Vec<String>,
    },
    /// An error whose message went through `otto_redact::redactor::Redactor`.
    ///
    /// The original variant is gone, so the classification callers need is
    /// carried as flags.
    #[error("{message}")]
    Redacted {
        message: String,
        cancelled: bool,
        empty_user_text: bool,
        invalid_compaction_summary: bool,
    },
    /// Everything else, carrying the error text.
    #[error("{0}")]
    Other(String),
}

fn detail(cause: &str) -> String {
    if cause.is_empty() {
        String::new()
    } else {
        format!(": {cause}")
    }
}

impl AgentError {
    /// Whether this error is, or wraps, cancellation.
    pub fn is_cancelled(&self) -> bool {
        matches!(
            self,
            Self::Provider(ProviderError::Cancelled)
                | Self::Redacted {
                    cancelled: true,
                    ..
                }
        )
    }

    /// Whether this is [`AgentError::NothingToCompact`].
    pub fn is_nothing_to_compact(&self) -> bool {
        matches!(self, Self::NothingToCompact)
    }

    /// Whether this is, or wraps, [`AgentError::EmptyUserText`].
    pub fn is_empty_user_text(&self) -> bool {
        matches!(
            self,
            Self::EmptyUserText
                | Self::Redacted {
                    empty_user_text: true,
                    ..
                }
        )
    }

    /// Whether this is, or wraps, [`AgentError::InvalidCompactionSummary`].
    pub fn is_invalid_compaction_summary(&self) -> bool {
        matches!(
            self,
            Self::InvalidCompactionSummary(_)
                | Self::Redacted {
                    invalid_compaction_summary: true,
                    ..
                }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_text_matches_the_sentinel_strings() {
        assert_eq!(
            AgentError::EmptyUserText.to_string(),
            "user text is required"
        );
        assert_eq!(
            AgentError::NothingToCompact.to_string(),
            "nothing to compact"
        );
        assert_eq!(
            AgentError::CurrentTurnTooLarge.to_string(),
            "current turn exceeds the retained input budget"
        );
        assert_eq!(
            AgentError::InvalidCompactionSummary(String::new()).to_string(),
            "invalid compaction summary"
        );
        assert_eq!(
            AgentError::InvalidCompactionSummary("response is empty".into()).to_string(),
            "invalid compaction summary: response is empty"
        );
    }

    fn redacted(
        cancelled: bool,
        empty_user_text: bool,
        invalid_compaction_summary: bool,
    ) -> AgentError {
        AgentError::Redacted {
            message: "redacted".into(),
            cancelled,
            empty_user_text,
            invalid_compaction_summary,
        }
    }

    /// `(is_cancelled, is_nothing_to_compact, is_empty_user_text,
    /// is_invalid_compaction_summary)` of an error.
    fn classes(error: &AgentError) -> (bool, bool, bool, bool) {
        (
            error.is_cancelled(),
            error.is_nothing_to_compact(),
            error.is_empty_user_text(),
            error.is_invalid_compaction_summary(),
        )
    }

    #[test]
    fn classification_matches_the_variant_or_the_redacted_flag() {
        let cases = [
            (
                AgentError::Provider(ProviderError::Cancelled),
                (true, false, false, false),
            ),
            (
                AgentError::Provider(ProviderError::DeadlineExceeded),
                (false, false, false, false),
            ),
            (AgentError::NothingToCompact, (false, true, false, false)),
            (AgentError::EmptyUserText, (false, false, true, false)),
            (
                AgentError::InvalidCompactionSummary("response is empty".into()),
                (false, false, false, true),
            ),
            (redacted(true, false, false), (true, false, false, false)),
            (redacted(false, true, false), (false, false, true, false)),
            (redacted(false, false, true), (false, false, false, true)),
            (redacted(false, false, false), (false, false, false, false)),
            (
                AgentError::Other("nothing to compact".into()),
                (false, false, false, false),
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(classes(&error), expected, "{error:?}");
        }
    }
}
