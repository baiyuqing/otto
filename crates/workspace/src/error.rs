//! The failure type of workspace identity and path functions.

/// Why a workspace identity or path operation failed. The `Display` text is
/// the text callers report to the user.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The identity marker breaks a validation rule or conflicts with the
    /// configured memory scope.
    #[error("workspace identity is invalid or conflicts with memory.workspace_ids")]
    InvalidIdentity,
    /// Any other failure, such as an I/O error. The message is complete.
    #[error("{0}")]
    Other(String),
}

impl Error {
    /// An error with no dedicated variant; the message is used verbatim.
    pub fn other(message: impl std::fmt::Display) -> Self {
        Self::Other(message.to_string())
    }
}
