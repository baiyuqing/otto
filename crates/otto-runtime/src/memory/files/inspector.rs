//! Read-only workspace inspector over the built-in store.

use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;

use chrono::{DateTime, Utc};
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use otto_core::agent::memory::{RecordLifecycle, RecordStatus};

use super::{FileStore, Snapshot, unavailable};
use crate::memory::evidence::{self, Evidence};
use crate::memory::validate::validate_record_ref;
use crate::memory::{
    Error, ErrorKind, ListRequest, NAMESPACE_WORKSPACE, Record, RecordPage, RecordRef, RecordState,
    Result, invalid_request,
};

impl FileStore {
    pub(super) fn workspace_inventory(
        &self,
        request: &ListRequest,
        selected: &[RecordRef],
    ) -> Result<(RecordPage, Vec<RecordLifecycle>)> {
        let [scope] = request.scopes.as_slice() else {
            return Err(invalid_request("expected one workspace scope"));
        };
        if request.all_scopes || scope.namespace != NAMESPACE_WORKSPACE {
            return Err(invalid_request("expected one workspace scope"));
        }
        let mut statuses = Vec::new();
        let page = Self::list_from(request, || {
            let _lock = self.inspector_lock()?;
            let snapshot = self.inspector_snapshot()?;
            let now = Utc::now();
            for reference in selected {
                let (revision, status) =
                    if &reference.scope != scope && reference.scope != self.user_scope {
                        (None, RecordStatus::Unknown)
                    } else if let Some(record) = snapshot.record(&reference.scope, &reference.id) {
                        (
                            Some(record.revision.to_string()),
                            inspector_status(&snapshot, record, now)?,
                        )
                    } else if snapshot
                        .tombstone(&reference.scope, &reference.id)
                        .is_some()
                    {
                        (None, RecordStatus::Forgotten)
                    } else {
                        (None, RecordStatus::Unknown)
                    };
                statuses.push(RecordLifecycle {
                    id: reference.id.clone(),
                    revision,
                    status,
                });
            }
            let mut eligible = Vec::new();
            for record in &snapshot.records {
                if &record.scope == scope
                    && record.effective(now)
                    && evidence_effective(&snapshot, record, now)?
                {
                    eligible.push(record.clone());
                }
            }
            Ok(eligible)
        })?;
        Ok((page, statuses))
    }

    pub(super) fn workspace_detail(
        &self,
        reference: &RecordRef,
        revision: &str,
    ) -> Result<Option<String>> {
        validate_record_ref(reference)?;
        if reference.scope.namespace != NAMESPACE_WORKSPACE {
            return Ok(None);
        }
        let _lock = self.inspector_lock()?;
        // A fresh, guarded read of current records only. No history or cached body.
        let snapshot = self.inspector_snapshot()?;
        let Some(record) = snapshot.record(&reference.scope, &reference.id) else {
            return Ok(None);
        };
        let now = Utc::now();
        if record.revision.to_string() != revision
            || !record.effective(now)
            || !evidence_effective(&snapshot, record, now)?
        {
            return Ok(None);
        }
        Ok(Some(record.text.clone()))
    }

    fn inspector_snapshot(&self) -> Result<Snapshot> {
        let mut snapshot = self.snapshot_raw()?;
        // A rejected tombstone can no longer tell us the scope of a forget,
        // but its ID still prevents us from displaying the corresponding body.
        let rejected: BTreeSet<_> = snapshot
            .invalid
            .iter()
            .map(|file| file.path.as_path())
            .collect();
        snapshot.records.retain(|record| {
            !rejected.contains(self.path("tombstones", &record.id, "json").as_path())
        });
        Ok(snapshot)
    }

    /// Take the existing store lock read-only so a native writer cannot change
    /// the files while validating current revisions and their evidence. Do not
    /// create the lock or write reconciliation/history/index files on this path.
    /// Fail immediately if a writer holds the lock rather than stall a local UI.
    fn inspector_lock(&self) -> Result<Flock<std::fs::File>> {
        self.ensure_open()?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.root.join(".lock"))
            .map_err(unavailable)?;
        Flock::lock(file, FlockArg::LockSharedNonblock).map_err(|(_, errno)| {
            Error::new(if errno == Errno::EWOULDBLOCK {
                ErrorKind::Busy
            } else {
                ErrorKind::Unavailable
            })
        })
    }
}

fn inspector_status(
    snapshot: &Snapshot,
    record: &Record,
    now: DateTime<Utc>,
) -> Result<RecordStatus> {
    Ok(match record.state() {
        RecordState::Active if record.expired(now) => RecordStatus::Expired,
        RecordState::Active
            if record.review_due(now) || !evidence_effective(snapshot, record, now)? =>
        {
            RecordStatus::NeedsReview
        }
        RecordState::Active => RecordStatus::Active,
        RecordState::NeedsReview => RecordStatus::NeedsReview,
        RecordState::Superseded => RecordStatus::Superseded {
            replacement_id: record.superseded_by.clone(),
        },
        RecordState::Retracted => RecordStatus::Retracted,
    })
}

/// Validate transitive record evidence without mutating the snapshot. Missing,
/// stale or cyclic evidence cannot prove eligibility for this inspector.
fn evidence_effective(snapshot: &Snapshot, record: &Record, now: DateTime<Utc>) -> Result<bool> {
    let mut pending = vec![(record, false)];
    let mut visiting = BTreeSet::new();
    let mut verified = BTreeSet::new();
    while let Some((record, exiting)) = pending.pop() {
        let id = record.id.as_str();
        if exiting {
            visiting.remove(id);
            verified.insert(id);
            continue;
        }
        if verified.contains(id) {
            continue;
        }
        if !record.effective(now) || !visiting.insert(id) {
            return Ok(false);
        }
        pending.push((record, true));
        for anchor in evidence::read(&record.metadata)? {
            if let Evidence::Record { id, revision, .. } = anchor {
                let Some(source) = snapshot.record(&record.scope, &id) else {
                    return Ok(false);
                };
                if source.revision != revision {
                    return Ok(false);
                }
                pending.push((source, false));
            }
        }
    }
    Ok(true)
}
