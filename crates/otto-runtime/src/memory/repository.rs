//! The memory persistence boundary consumed by [`super::Service`].

use chrono::{DateTime, Utc};

use super::{
    Candidate, CandidateListRequest, CandidatePage, CandidateRef, ForgetOutcome, ListRequest,
    Record, RecordHistory, RecordKey, RecordPage, RecordRef, Result, RetrievalRequest,
    RetrievalResult, Scope, StandingUsage, StoreForgetRequest, StoreRestoreRequest,
    StoreReviewRequest, StoreSetStateRequest, StoreVerifyRequest, Tombstone, UpsertRequest,
};

/// Construction inputs owned by the memory domain, independent of a backend.
pub struct MemoryOptions {
    pub busy_timeout: std::time::Duration,
    pub new_id: Box<dyn Fn() -> Result<String> + Send + Sync>,
    pub guard: Box<dyn super::guard::ContentGuard>,
}
impl Default for MemoryOptions {
    fn default() -> Self {
        Self {
            busy_timeout: std::time::Duration::from_secs(5),
            new_id: Box::new(super::new_id),
            guard: Box::new(super::guard::DefaultGuard),
        }
    }
}

/// Persists memory domain operations without exposing a backend to the service.
pub trait MemoryStore: Send + Sync {
    fn refresh_indexes(&self) -> Result<()> {
        Ok(())
    }
    fn directory(&self) -> Option<&std::path::Path> {
        None
    }
    fn identity(&self) -> Result<super::StoreIdentity>;
    fn encryption_at_rest(&self) -> bool {
        false
    }
    fn close(&self) -> Result<()>;
    fn get(&self, reference: &RecordRef) -> Result<Record>;
    fn get_by_key(&self, key: &RecordKey) -> Result<Record>;
    fn list(&self, request: &ListRequest) -> Result<RecordPage>;
    /// Inspector-only view: implementations must not write or reconcile on disk.
    /// `selected` contains references from the same session's recall snapshot.
    #[doc(hidden)]
    fn workspace_inventory(
        &self,
        _request: &ListRequest,
        _selected: &[RecordRef],
    ) -> Result<(RecordPage, Vec<otto_core::agent::memory::RecordLifecycle>)> {
        Err(super::Error::new(super::ErrorKind::Unsupported))
    }
    /// Inspector-only read of a guarded, currently effective revision.
    #[doc(hidden)]
    fn workspace_detail(&self, _reference: &RecordRef, _revision: &str) -> Result<Option<String>> {
        Err(super::Error::new(super::ErrorKind::Unsupported))
    }
    fn get_tombstone(&self, reference: &RecordRef) -> Result<Tombstone>;
    fn get_candidate(&self, reference: &CandidateRef) -> Result<Candidate>;
    fn list_candidates(&self, request: &CandidateListRequest) -> Result<CandidatePage>;
    fn retrieve(&self, request: &RetrievalRequest) -> Result<RetrievalResult>;
    /// Selects the records of one recall. A store without a generated
    /// project memory file keeps the default: the ranking of `retrieve`, with
    /// no project selection. `observer` is given for an automatic agent turn;
    /// the file store reports its local evidence timing to it.
    fn recall(
        &self,
        request: &RetrievalRequest,
        _observer: Option<&otto_core::agent::memory::MemoryObserver>,
    ) -> Result<super::RecallRetrieval> {
        Ok(super::RecallRetrieval {
            page: self.retrieve(request)?,
            project: None,
        })
    }
    fn upsert_within_standing_budget(&self, request: &UpsertRequest) -> Result<Record>;
    fn standing_usage(&self, user_scope: &Scope, now: DateTime<Utc>) -> Result<StandingUsage>;
    fn standing_records(&self, user_scope: &Scope, now: DateTime<Utc>) -> Result<Vec<Record>>;
    /// Writes the tombstone, removes the record's text copies the store holds
    /// (record file, revision history, pending candidates that target it) and
    /// reports each copy.
    fn forget(&self, request: &StoreForgetRequest) -> Result<ForgetOutcome>;
    /// The revisions of an active record, ascending, the current record last.
    fn history(&self, reference: &RecordRef) -> Result<RecordHistory>;
    /// Writes a new revision whose content equals an earlier one.
    fn restore(&self, request: &StoreRestoreRequest) -> Result<Record>;
    /// Writes a new revision with the requested lifecycle state; the content
    /// fields and `updated_at` are unchanged.
    fn set_state(&self, request: &StoreSetStateRequest) -> Result<Record>;
    /// Writes a new revision that records a verification; the content fields
    /// and `updated_at` are unchanged.
    fn verify(&self, request: &StoreVerifyRequest) -> Result<Record>;
    fn review_within_standing_budget(
        &self,
        request: &StoreReviewRequest,
    ) -> Result<super::ReviewResult>;
    fn propose(&self, candidates: &[Candidate]) -> Result<Vec<Candidate>>;
    fn check_proposals(&self, candidates: &[Candidate]) -> Result<()>;
}
