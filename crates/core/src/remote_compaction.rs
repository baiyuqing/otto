//! The provider-managed compaction item that a provider request and response
//! carry.
//!
//! The encrypted content is intentionally never included in `Debug` output.
//! Its validation and its session-record encoding are in `otto-transcript`.

use std::fmt;

/// An opaque provider-managed compaction item.
#[derive(Clone, PartialEq, Eq)]
pub struct RemoteCompaction {
    pub provider: String,
    pub id: String,
    pub encrypted_content: String,
}

impl fmt::Debug for RemoteCompaction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RemoteCompaction")
            .field("provider", &self.provider)
            .field("id", &self.id)
            .field("encrypted_content", &"[REDACTED]")
            .finish()
    }
}

#[cfg(test)]
#[path = "remote_compaction_tests.rs"]
mod tests;
