//! The errors a transcript store returns when it rejects an append.
//!
//! [`SessionError`] is part of [`crate::agent_error::AgentError`], so it is a
//! core contract. The `Session` port that returns it is in `otto-transcript`.

use crate::model::ValidationError;

/// Why an operation fact could not be encoded, decoded or recorded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OperationFactError {
    #[error("malformed otto.operation v1 fact: {0}")]
    Malformed(String),
    #[error("unsupported otto.operation schema version {0}")]
    UnsupportedSchema(u32),
    #[error("invalid otto.operation fact: {0}")]
    Invalid(&'static str),
    #[error(transparent)]
    Validation(ValidationError),
    #[error("operation history conflict: {0}")]
    Conflict(&'static str),
}

/// Why a message could not be appended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionError {
    /// The message itself is malformed. See [`crate::model::Message::validate`].
    #[error(transparent)]
    Invalid(#[from] ValidationError),
    /// The message is well formed but breaks the tool-call ordering rule.
    #[error("{0}")]
    Sequence(&'static str),
    /// An operation fact is malformed or conflicts with prior history.
    #[error(transparent)]
    Operation(#[from] OperationFactError),
    /// The message is well formed but could not be persisted. Only a
    /// file-backed session produces this; the in-memory session never does.
    #[error("{0}")]
    Persist(String),
}
