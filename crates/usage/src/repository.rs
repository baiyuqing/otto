//! Read and write operations over persisted usage.

use super::{Analysis, Result, Sink, Summary};

/// Usage persistence used by collection and the runtime's aggregate queries.
pub trait UsageRepository: Sink {
    fn summary(&self, session_id: Option<&str>) -> Result<Summary>;
    /// One snapshot of reported calls, scoped by both ledger identifiers.
    fn recorded(&self, _workspace: &str, _session: &str) -> Result<Option<super::RecordedUsage>> {
        Ok(None)
    }
    fn daily(&self, days: u16, session_id: Option<&str>) -> Result<Analysis>;
}

#[cfg(test)]
mod default_tests;
