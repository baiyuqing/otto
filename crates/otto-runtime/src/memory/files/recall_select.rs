//! Selection for automatic recall.
//!
//! The workspace-scope records of one recall are the records of the project's
//! generated `MEMORY.md`. [`project_set`] decides which records belong to the
//! file and in which order; the file writer and the recall selection both call
//! it, so the text sent to the model is a prefix of the file.
//!
//! Search ranking (`FileStore::retrieve`) does not use this module.

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use super::retrieve::{
    RetrievalCandidate, Selection, rank_snapshot, record_cost, retrieval_scopes, select_page,
};
use super::{FileStore, Snapshot};
use crate::memory::guard::{ContentGuard, guard_record};
use crate::memory::validate::validate_retrieval_request;
use crate::memory::{
    ProjectSelection, RecallRetrieval, Record, Result, RetrievalMatch, RetrievalRequest, Scope,
};

/// The heading of a record in `MEMORY.md`: the first label, else the kind.
pub(crate) fn topic(record: &Record) -> &str {
    record.labels.first().unwrap_or(&record.kind)
}

/// The effective records of `scope` that `MEMORY.md` lists, in file order:
/// topic ascending, then `created_at` ascending, then id ascending.
/// `updated_at` does not affect the order, so rewriting a record does not move
/// it. Of several records with the same trimmed text, the most recently
/// updated one (then the lowest id) is kept.
pub(super) fn project_set<'a>(
    snapshot: &'a Snapshot,
    scope: &Scope,
    now: DateTime<Utc>,
) -> Vec<&'a Record> {
    let mut by_text: std::collections::HashMap<[u8; 32], &Record> =
        std::collections::HashMap::new();
    for record in &snapshot.records {
        if &record.scope != scope || !record.effective(now) {
            continue;
        }
        let digest: [u8; 32] = Sha256::digest(record.text.trim().as_bytes()).into();
        let entry = by_text.entry(digest).or_insert(record);
        if (record.updated_at, std::cmp::Reverse(&record.id))
            > (entry.updated_at, std::cmp::Reverse(&entry.id))
        {
            *entry = record;
        }
    }
    let mut records: Vec<&Record> = by_text.into_values().collect();
    records.sort_by(|left, right| {
        topic(left)
            .cmp(topic(right))
            .then_with(|| left.created_at.cmp(&right.created_at))
            .then_with(|| left.id.cmp(&right.id))
    });
    records
}

/// The content of `MEMORY.md` for `records` in file order.
pub(super) fn project_text(records: &[&Record]) -> String {
    let core: Vec<_> = records
        .iter()
        .map(|record| crate::memory::service::core_record((*record).clone(), false))
        .collect();
    let refs: Vec<_> = core.iter().collect();
    otto_core::agent::memory::render_project_memory(&refs)
}

/// Whether a selection applies the recall limits or lifts them (used by the
/// trial to measure the unlimited result).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Admit {
    Within,
    All,
}

/// What one recall selected. `selection` holds the standing records and the
/// user-scope records under `limit`; `project` holds the workspace-scope
/// records that fit `token_budget`, in file order.
pub(super) struct RecallSelection {
    pub selection: Selection,
    pub project: Vec<Record>,
    pub project_omitted: usize,
    pub project_tokens: usize,
}

impl RecallSelection {
    /// The selected records in render order: standing records that are not in
    /// the project text, the project records in file order, then the remaining
    /// user-scope records. A standing record that is in the project text
    /// appears once, at its place in the file order, with both flags set.
    pub fn matches(&self) -> Vec<RetrievalMatch> {
        let in_file: std::collections::BTreeSet<&str> = self
            .project
            .iter()
            .map(|record| record.id.as_str())
            .collect();
        let standing_ids: std::collections::BTreeSet<&str> = self
            .selection
            .page
            .matches
            .iter()
            .filter(|entry| entry.standing)
            .map(|entry| entry.record.id.as_str())
            .collect();
        let mut matches = Vec::new();
        for entry in &self.selection.page.matches {
            if entry.standing && !in_file.contains(entry.record.id.as_str()) {
                matches.push(entry.clone());
            }
        }
        for record in &self.project {
            matches.push(RetrievalMatch {
                record: record.clone(),
                standing: standing_ids.contains(record.id.as_str()),
                in_project_file: true,
            });
        }
        matches.extend(
            self.selection
                .page
                .matches
                .iter()
                .filter(|entry| !entry.standing)
                .cloned(),
        );
        matches
    }

    pub fn used_tokens(&self) -> usize {
        self.selection.page.used_tokens + self.project_tokens
    }
}

/// Selects the records of one recall from ranked candidates.
///
/// Every effective workspace-scope record is a project record. `limit` does
/// not bound them; `token_budget` does: records are added in file order and
/// the first one that does not fit ends the list. The standing records (which
/// include a workspace record that replaced a standing user record by key) and
/// the user-scope records are selected by [`select_page`] from the tokens that
/// remain, with the standing budget applying to the standing ones.
pub(super) fn select_recall(
    snapshot: &Snapshot,
    request: &RetrievalRequest,
    guard: &dyn ContentGuard,
    ranked: &[RetrievalCandidate],
    admit: Admit,
) -> Result<RecallSelection> {
    let (_, workspace) = retrieval_scopes(&request.scopes);
    let set: Vec<&Record> = workspace
        .iter()
        .flat_map(|scope| project_set(snapshot, scope, request.now))
        .filter(|record| request.kinds.is_empty() || request.kinds.contains(&record.kind))
        .collect();
    let mut project = Vec::new();
    let mut project_tokens = 0;
    for record in &set {
        guard_record(guard, record)?;
    }
    for record in &set {
        let cost = record_cost(request.estimate_tokens, record);
        if admit == Admit::Within && project_tokens + cost > request.token_budget {
            break;
        }
        project_tokens += cost;
        project.push((*record).clone());
    }
    let user_side: Vec<RetrievalCandidate> = ranked
        .iter()
        .filter(|candidate| !candidate.is_workspace() || candidate.is_standing())
        .cloned()
        .collect();
    let remaining = RetrievalRequest {
        token_budget: request.token_budget.saturating_sub(project_tokens),
        ..request.clone()
    };
    let mut selection = select_page(&remaining, guard, &user_side, 0, admit == Admit::All)?;
    let project_omitted = set.len() - project.len();
    selection.stopped_by_budget |= project_omitted > 0;
    Ok(RecallSelection {
        selection,
        project,
        project_omitted,
        project_tokens,
    })
}

impl FileStore {
    /// Selects the records of one recall; see [`select_recall`]. With
    /// `observer` (an automatic agent turn) the snapshot reports its evidence
    /// reconcile timing.
    pub fn recall(
        &self,
        request: &RetrievalRequest,
        observer: Option<&otto_core::agent::memory::MemoryObserver>,
    ) -> Result<RecallRetrieval> {
        validate_retrieval_request(request)?;
        let snapshot = self.snapshot_inner(observer)?;
        let (ranked, _) = rank_snapshot(&snapshot, request, &[]);
        let selected = select_recall(&snapshot, request, self.guard(), &ranked, Admit::Within)?;
        let project = retrieval_scopes(&request.scopes)
            .1
            .map(|scope| ProjectSelection {
                scope,
                omitted: selected.project_omitted,
            });
        Ok(RecallRetrieval {
            page: crate::memory::RetrievalResult {
                matches: selected.matches(),
                used_tokens: selected.used_tokens(),
                next_cursor: String::new(),
            },
            project,
        })
    }
}
