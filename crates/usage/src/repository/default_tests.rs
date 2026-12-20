//! The default `UsageRepository::recorded` method of a repository without a
//! per-call ledger.

use super::super::{ApiOperationRecord, UsageRecord};
use super::*;

/// Stores nothing and keeps the default `recorded` method.
struct LedgerlessRepository;

impl Sink for LedgerlessRepository {
    fn append(&self, _record: &UsageRecord) -> Result<()> {
        Ok(())
    }

    fn append_api_operation(&self, _record: &ApiOperationRecord) -> Result<()> {
        Ok(())
    }
}

impl UsageRepository for LedgerlessRepository {
    fn summary(&self, _session_id: Option<&str>) -> Result<Summary> {
        Ok(Summary::default())
    }

    fn daily(&self, days: u16, _session_id: Option<&str>) -> Result<Analysis> {
        Analysis::empty(days)
    }
}

#[test]
fn repository_without_a_ledger_reports_no_recorded_usage() {
    let repository: &dyn UsageRepository = &LedgerlessRepository;
    assert_eq!(repository.recorded("workspace", "session"), Ok(None));
    assert_eq!(repository.recorded("", ""), Ok(None));
}
