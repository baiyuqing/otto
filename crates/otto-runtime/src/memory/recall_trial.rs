//! Anonymous diagnostic measurements of the built-in file backend.

use std::path::Path;

use otto_core::agent::context_estimate::estimate_message;
use otto_core::agent::memory::{ProjectIndex, render_memory_context};
use otto_core::model::{Block, Message, Role};
use serde::Serialize;

use super::adapter::project_recall;
use super::files::recall_trial as store;
use super::service::core_record;
use super::{
    MAX_RECALL_RECORDS, MAX_RETRIEVAL_CANDIDATES, MAX_STANDING_TOKENS, MAX_TOKEN_BUDGET,
    STANDING_ROW_GUARD,
};

/// Anonymous counts only. Workspace rows are sorted by their measurements, not
/// by a name or identifier; shared user memory can contribute to multiple rows.
#[derive(Serialize)]
pub struct RecallTrialReport {
    pub(super) limits: Limits,
    pub(super) unreadable_record_files: usize,
    pub(super) unreadable_tombstone_files: usize,
    pub(super) tombstone_shadowed_records: usize,
    pub(super) duplicate_active_key_records: usize,
    pub(super) workspaces: Vec<WorkspaceMeasurement>,
}

/// Measure native recall for each workspace scope discovered in record files or
/// tombstones, paired with the store's user scope. This does not discover live
/// workspaces, load runtime configuration, call plugins, or take the store lock.
/// A store being edited concurrently can yield a mixed snapshot.
///
/// `current` models the first page of the default-guard native binding and,
/// separately, the built-in neutral adapter's serialized admission gate before
/// port-result validation or client-side redaction. Rendered estimates use
/// the native agent projection for each admitted set; they exclude retractions,
/// other prompt content, configured exact-secret redaction and provider framing.
/// `all_fit` lifts page, standing-token and adapter admission limits but retains
/// rank caps. It is not a configuration recommendation or an estimate of the
/// minimum configuration that would admit the same records. When inputs were
/// skipped or ranks were capped, replacement and duplicate counts are unknown.
/// Lifecycle counts describe readable records; review-due and expired counts
/// can overlap. An absent evidence source without a tombstone does not by
/// itself exclude a dependent.
///
/// Returns a bounded error for an absent/inaccessible store, invalid budget,
/// or a scan exceeding the trial's own limits. Never creates or alters a store.
pub fn recall_trial(
    root: &Path,
    max_results: i64,
    recall_tokens: i64,
) -> super::Result<RecallTrialReport> {
    let max_results = usize::try_from(max_results).unwrap_or(0);
    let recall_tokens = usize::try_from(recall_tokens).unwrap_or(0);
    if !(1..=MAX_RECALL_RECORDS).contains(&max_results)
        || !(1..=MAX_TOKEN_BUDGET).contains(&recall_tokens)
    {
        return Err(super::Error::new(super::ErrorKind::InvalidRequest));
    }
    store::run(root, max_results, recall_tokens, chrono::Utc::now())
}

#[derive(Serialize)]
pub(super) struct Limits {
    max_results: usize,
    recall_tokens: usize,
    native_max_results: usize,
    native_max_recall_tokens: usize,
    native_standing_tokens: usize,
    native_standing_rows: usize,
    native_candidates: usize,
    trial_directory_entries: usize,
    trial_workspaces: usize,
    trial_file_bytes: u64,
}

impl Limits {
    pub(super) fn new(max_results: usize, recall_tokens: usize) -> Self {
        Self {
            max_results,
            recall_tokens,
            native_max_results: MAX_RECALL_RECORDS,
            native_max_recall_tokens: MAX_TOKEN_BUDGET,
            native_standing_tokens: MAX_STANDING_TOKENS,
            native_standing_rows: STANDING_ROW_GUARD,
            native_candidates: MAX_RETRIEVAL_CANDIDATES,
            trial_directory_entries: store::DIRECTORY_ENTRY_LIMIT,
            trial_workspaces: store::WORKSPACE_LIMIT,
            trial_file_bytes: store::FILE_BYTES,
        }
    }
}

#[derive(Default, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct WorkspaceMeasurement {
    pub(super) inactive_records: usize,
    pub(super) review_due_records: usize,
    pub(super) expired_records: usize,
    pub(super) evidence_invalidated_records: usize,
    pub(super) evidence_unknown_records: usize,
    pub(super) standing_rows_truncated: bool,
    pub(super) candidates_truncated: bool,
    // At a rank cap only the presented candidates were checked for collisions.
    pub(super) workspace_replacements: Option<usize>,
    pub(super) text_duplicates: Option<usize>,
    pub(super) current: Admission,
    pub(super) all_fit: Admission,
}

#[derive(Default, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Admission {
    pub(super) native: TokenMeasurement,
    pub(super) adapter: TokenMeasurement,
    pub(super) native_oversized_examined: usize,
    pub(super) native_stopped_by_limit: bool,
    pub(super) native_stopped_by_budget: bool,
    pub(super) native_standing_budget_omitted: usize,
    pub(super) native_standing_budget_tokens: usize,
}

#[derive(Default, Serialize, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct TokenMeasurement {
    plain_records: usize,
    standing_records: usize,
    // Native: recall-budget debit (non-standing only); adapter: serialized
    // budget debit including standing items. Neither is rendered cost.
    budget_tokens: usize,
    rendered_message_tokens: i64,
}

pub(super) fn measure(
    identity: &str,
    selection: Vec<super::RetrievalMatch>,
    project: Option<ProjectIndex>,
    budget_tokens: usize,
    limit: usize,
    token_budget: usize,
) -> super::Result<(TokenMeasurement, TokenMeasurement)> {
    use std::collections::BTreeMap;

    let native: Vec<_> = selection
        .iter()
        .map(|entry| otto_core::agent::memory::Record {
            in_project_file: entry.in_project_file,
            ..core_record(entry.record.clone(), entry.standing)
        })
        .collect();
    let native_measurement = token_measurement(&native, project.as_ref(), budget_tokens);
    let by_id: BTreeMap<_, _> = native.into_iter().map(|r| (r.id.clone(), r)).collect();
    let projected = project_recall(
        identity,
        selection
            .into_iter()
            .map(|entry| (entry.record, entry.standing)),
        limit,
        token_budget,
    )
    .map_err(|_| super::Error::new(super::ErrorKind::Unavailable))?;
    let admitted = projected
        .items
        .into_iter()
        .map(|item| {
            item.reference
                .and_then(|reference| by_id.get(&reference.id))
                .cloned()
                .ok_or_else(|| super::Error::new(super::ErrorKind::Unavailable))
        })
        .collect::<super::Result<Vec<_>>>()?;
    Ok((
        native_measurement,
        token_measurement(&admitted, None, projected.used_tokens.unwrap_or_default()),
    ))
}

fn token_measurement(
    records: &[otto_core::agent::memory::Record],
    project: Option<&ProjectIndex>,
    budget_tokens: usize,
) -> TokenMeasurement {
    let standing_records = records.iter().filter(|record| record.standing).count();
    let text = render_memory_context(records, project);
    let rendered_message_tokens = if text.is_empty() {
        0
    } else {
        estimate_message(&Message {
            role: Role::User,
            blocks: vec![Block::text(text)],
            ..Message::default()
        })
    };
    TokenMeasurement {
        plain_records: records.len() - standing_records,
        standing_records,
        budget_tokens,
        rendered_message_tokens,
    }
}
