//! The error of the management requests.
//!
//! Frontends that print text keep the exact message through `Display`.

/// What a client can do about a failed management request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagementErrorKind {
    /// Memory is not wired for this session.
    Unavailable,
    /// The request or its arguments are malformed.
    Invalid,
    /// Anything else; the message is for operators, not clients.
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagementError {
    pub kind: ManagementErrorKind,
    pub message: String,
}

impl ManagementError {
    pub fn new(kind: ManagementErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn unavailable() -> Self {
        Self::new(ManagementErrorKind::Unavailable, "memory is not available")
    }
}

impl std::fmt::Display for ManagementError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ManagementError {}
