//! Read-only sampling of a pre-existing native store. This module cannot open a
//! `FileStore`: even a normal retrieval can reconcile and publish records.

use std::io::Read;
use std::os::fd::OwnedFd;
use std::path::Path;

use chrono::{DateTime, Utc};
use otto_platform::fsops::{self, Dir};

use super::evidence::evidence_status;
use super::recall_select::{Admit, RecallSelection, select_recall};
use super::retrieve::rank_snapshot;
use super::{FileStore, IdentityWire, Snapshot, check_identity_ids, parse_record, parse_tombstone};
use crate::memory::Result as TrialResult;
use crate::memory::guard::{DefaultGuard, guard_record};
use crate::memory::recall_trial::{
    Admission, Limits, RecallTrialReport, WorkspaceMeasurement, measure,
};
use crate::memory::validate::validate_retrieval_request;
use crate::memory::{
    Error, ErrorKind, NAMESPACE_USER, NAMESPACE_WORKSPACE, RetrievalRequest, Scope,
};
use otto_core::agent::memory::ProjectIndex;

pub(in crate::memory) const FILE_BYTES: u64 = super::MAX_FILE_BYTES;
pub(in crate::memory) const DIRECTORY_ENTRY_LIMIT: usize = 4096;
pub(in crate::memory) const WORKSPACE_LIMIT: usize = 128;

fn unavailable<T>(_: T) -> Error {
    Error::new(ErrorKind::Unavailable)
}

fn open_file(dir: &Dir, name: &str) -> std::io::Result<std::fs::File> {
    use nix::libc::{O_NONBLOCK, O_RDONLY};
    fsops::open_at_no_follow(dir, name, O_RDONLY | O_NONBLOCK)
}

fn read_file(file: std::fs::File) -> std::io::Result<Vec<u8>> {
    if !file.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(super::MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > super::MAX_FILE_BYTES {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

// Use pinned directory handles and never follow links (including links swapped
// in after enumeration). Read only the inputs to native recall and evidence.
fn read_entries<T>(
    root: &Dir,
    directory: &str,
    suffix: &str,
    parse: impl Fn(&str, &str) -> Result<T, String>,
) -> TrialResult<(Vec<T>, usize)> {
    use nix::libc::{O_DIRECTORY, O_RDONLY};
    let dir = fsops::open_dir_at_no_follow(root, directory).map_err(unavailable)?;
    let listing =
        fsops::open_at_no_follow(&dir, ".", O_RDONLY | O_DIRECTORY).map_err(unavailable)?;
    let mut listing = nix::dir::Dir::from_fd(OwnedFd::from(listing)).map_err(unavailable)?;
    let mut rows = Vec::new();
    let mut rejected = 0;
    for (index, entry) in listing.iter().enumerate() {
        if index >= DIRECTORY_ENTRY_LIMIT {
            return Err(unavailable(()));
        }
        let entry = entry.map_err(unavailable)?;
        let bytes = entry.file_name().to_bytes();
        if bytes.starts_with(b".") || !bytes.ends_with(suffix.as_bytes()) {
            continue;
        }
        let row = (|| {
            let name = std::str::from_utf8(bytes).ok()?;
            let id = name.strip_suffix(suffix)?;
            if !super::valid_file_id(id) {
                return None;
            }
            let content = String::from_utf8(read_file(open_file(&dir, name).ok()?).ok()?).ok()?;
            Some((id.to_owned(), parse(id, &content).ok()?))
        })();
        if let Some(row) = row {
            rows.push(row);
        } else {
            rejected += 1;
        }
    }
    rows.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    Ok((rows.into_iter().map(|(_, row)| row).collect(), rejected))
}

pub(in crate::memory) fn run(
    root: &Path,
    limit: usize,
    token_budget: usize,
    now: DateTime<Utc>,
) -> TrialResult<RecallTrialReport> {
    run_with_observer(root, limit, token_budget, now, |_| {})
}

fn run_with_observer(
    root: &Path,
    limit: usize,
    token_budget: usize,
    now: DateTime<Utc>,
    mut observe: impl FnMut(&[crate::memory::RetrievalMatch]),
) -> TrialResult<RecallTrialReport> {
    let dir = fsops::open_dir_no_follow(root).map_err(unavailable)?;
    let identity: IdentityWire = serde_json::from_slice(
        &read_file(open_file(&dir, "identity.json").map_err(unavailable)?).map_err(unavailable)?,
    )
    .map_err(unavailable)?;
    let guard = DefaultGuard;
    check_identity_ids(&guard, &identity.database_id, &identity.user_scope_id)
        .map_err(unavailable)?;
    if !otto_core::memory::valid_opaque_id(&identity.database_id, otto_core::memory::MAX_ID_BYTES) {
        return Err(unavailable(()));
    }
    let user = Scope::new(NAMESPACE_USER, &identity.user_scope_id);
    let (tombstones, unreadable_tombstone_files) =
        read_entries(&dir, "tombstones", ".json", parse_tombstone)?;
    let (found, unreadable_record_files) = read_entries(&dir, "records", ".md", |id, text| {
        let record = parse_record(id, text)?;
        guard_record(&guard, &record).map_err(|_| "guard".to_owned())?;
        Ok(record)
    })?;
    let workspaces: std::collections::BTreeSet<_> = found
        .iter()
        .map(|record| &record.scope)
        .chain(tombstones.iter().map(|row| &row.scope))
        .filter(|scope| scope.namespace == NAMESPACE_WORKSPACE)
        .cloned()
        .collect();
    if workspaces.len() > WORKSPACE_LIMIT {
        return Err(unavailable(()));
    }
    let found_count = found.len();
    let mut conflicts = Vec::new();
    let records = FileStore::resolve_records(found, &tombstones, &mut conflicts, root);
    let tombstone_shadowed_records = found_count - records.len() - conflicts.len();
    let mut snapshot = Snapshot {
        records,
        tombstones,
        candidates: Vec::new(),
        invalid: Vec::new(),
    };
    let evidence = reconcile_in_memory(&mut snapshot, now)?;
    let mut measurements = Vec::new();
    for workspace in workspaces {
        let workspace_id = workspace.id.clone();
        let request = RetrievalRequest {
            scopes: vec![user.clone(), workspace],
            include_baseline: true,
            limit,
            token_budget,
            now,
            query: String::new(),
            kinds: Vec::new(),
            labels: Vec::new(),
            include_expired: false,
            cursor: String::new(),
            estimate_tokens: None,
        };
        validate_retrieval_request(&request).map_err(unavailable)?;
        let (ranked, ranking) = rank_snapshot(&snapshot, &request, &[]);
        let current = select_recall(&snapshot, &request, &guard, &ranked, Admit::Within)
            .map_err(unavailable)?;
        observe(&current.matches());
        let all_fit =
            select_recall(&snapshot, &request, &guard, &ranked, Admit::All).map_err(unavailable)?;
        let index = |selected: &RecallSelection| ProjectIndex {
            path: super::workspace_index::project_display_path(&workspace_id),
            omitted: selected.project_omitted,
        };
        let incomplete = ranking.standing_rows_truncated
            || ranking.candidates_truncated
            || unreadable_record_files > 0
            || unreadable_tombstone_files > 0;
        let mut row = WorkspaceMeasurement {
            standing_rows_truncated: ranking.standing_rows_truncated,
            candidates_truncated: ranking.candidates_truncated,
            workspace_replacements: (!incomplete).then_some(ranking.workspace_replacements),
            text_duplicates: (!incomplete).then_some(ranking.text_duplicates),
            current: admission(
                &identity.database_id,
                &current,
                Some(index(&current)),
                limit,
                token_budget,
            )?,
            all_fit: admission(
                &identity.database_id,
                &all_fit,
                Some(index(&all_fit)),
                usize::MAX,
                usize::MAX,
            )?,
            ..WorkspaceMeasurement::default()
        };
        for (record, status) in snapshot.records.iter().zip(&evidence) {
            if !request.scopes.contains(&record.scope) {
                continue;
            }
            if status.invalid {
                row.evidence_invalidated_records += 1;
            } else if record.state() != crate::memory::RecordState::Active {
                row.inactive_records += 1;
            } else {
                row.evidence_unknown_records += usize::from(status.unknown);
                row.review_due_records += usize::from(record.review_due(now));
                row.expired_records += usize::from(record.expired(now));
            }
        }
        measurements.push(row);
    }
    // No ordering based on workspace IDs, even internally derived ones, is
    // preserved in the anonymous report.
    measurements.sort_unstable();
    Ok(RecallTrialReport {
        limits: Limits::new(limit, token_budget),
        unreadable_record_files,
        unreadable_tombstone_files,
        tombstone_shadowed_records,
        duplicate_active_key_records: conflicts.len(),
        workspaces: measurements,
    })
}

fn admission(
    identity: &str,
    selected: &RecallSelection,
    project: Option<ProjectIndex>,
    limit: usize,
    token_budget: usize,
) -> TrialResult<Admission> {
    let selection = &selected.selection;
    let (native, adapter) = measure(
        identity,
        selected.matches(),
        project,
        selected.used_tokens(),
        limit,
        token_budget,
    )?;
    Ok(Admission {
        native,
        adapter,
        native_oversized_examined: selection.oversized_examined,
        native_stopped_by_limit: selection.stopped_by_limit,
        native_stopped_by_budget: selection.stopped_by_budget,
        native_standing_budget_omitted: selection.standing_budget_omitted,
        native_standing_budget_tokens: selection.standing_budget_tokens,
    })
}

#[cfg(test)]
mod tests;

/// Project the native reconciliation fixed point without changing revision,
/// history, or disk. Any newly inactive source invalidates its same-scope
/// dependents even if their anchor's revision would still match.
fn reconcile_in_memory(
    snapshot: &mut Snapshot,
    now: DateTime<Utc>,
) -> TrialResult<Vec<super::evidence::EvidenceStatus>> {
    use crate::memory::RecordState;
    use crate::memory::evidence::{self, Evidence};
    use std::collections::BTreeMap;

    let mut dependents: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut outcome = Vec::with_capacity(snapshot.records.len());
    let mut pending = Vec::new();
    for (index, record) in snapshot.records.iter().enumerate() {
        let mut status = super::evidence::EvidenceStatus::default();
        if record.state() == RecordState::Active {
            status = evidence_status(snapshot, record, now).map_err(unavailable)?;
            if status.invalid {
                pending.push(index);
            }
            for anchor in evidence::read(&record.metadata).map_err(unavailable)? {
                if let Evidence::Record { id, .. } = anchor {
                    dependents
                        .entry((record.scope.clone(), id))
                        .or_default()
                        .push(index);
                }
            }
        }
        outcome.push(status);
    }
    while let Some(index) = pending.pop() {
        let record = &mut snapshot.records[index];
        if record.revision == u64::MAX {
            return Err(unavailable(()));
        }
        record.phase = record.phase.needs_rebind();
        if let Some(children) = dependents.remove(&(record.scope.clone(), record.id.clone())) {
            for child in children {
                if !outcome[child].invalid {
                    outcome[child].invalid = true;
                    pending.push(child);
                }
            }
        }
    }
    Ok(outcome)
}
