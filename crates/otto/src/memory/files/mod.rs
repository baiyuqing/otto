//! The file-backed memory store.
//!
//! One directory holds the whole store: `records/<id>.md` (Markdown with
//! frontmatter), `tombstones/<id>.json`, pending `candidates/<id>.json`,
//! decided `candidates/archive/<id>.json`, `identity.json` and the `.lock` file.
//! A person can read and edit record files; the next operation sees the edit.
//!
//! Writes take an exclusive `flock` on `.lock`, re-read the directory and
//! durably reconcile evidence invalidation before and after the change. Reads take
//! no lock unless the loaded snapshot holds an active record that its evidence
//! invalidates; then they take the lock, re-read the directory and reconcile.
//! Writes publish each file with an atomic rename. A file that disappears
//! during loading is tolerated, without treating it as evidence retirement.
//!
//! Normal snapshots load active files only; decided candidate receipts are
//! read by ID or scanned only for an explicit history listing.

mod candidate_archive;
mod candidates;
mod cursor;
mod evidence;
mod format;

pub(crate) fn valid_evidence_id(id: &str) -> bool {
    format::valid_file_id(id)
}
mod history;
mod inspector;
mod lifecycle;
mod recall_select;
pub(super) mod recall_trial;
mod records;
mod retrieve;
mod workspace_index;
pub(crate) use workspace_index::{project_display_path, scope_directory};
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};

use self::format::{
    IdentityWire, MAX_FILE_BYTES, encode_candidate_file, encode_record_file, encode_tombstone_file,
    parse_candidate, parse_record, parse_tombstone, valid_file_id,
};
use crate::memory::guard::{ContentGuard, guard_candidate, guard_record};
use crate::memory::repository::MemoryOptions;
use crate::memory::{
    Candidate, Error, ErrorKind, GuardField, GuardInput, MAX_ID_BYTES, Record, RecordState, Result,
    Scope, StoreIdentity, Tombstone,
};
use otto_platform::fsops::{self, PosixPublish, Publish, PublishMode};

#[cfg(test)]
pub(crate) use self::retrieve::record_cost;

const SCHEMA_VERSION: i64 = 1;
const LOCK_RETRY: Duration = Duration::from_millis(10);

/// A file the store did not read: unparseable, failing validation or the
/// content guard, or a record that lost a duplicate-key conflict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InvalidFile {
    pub path: PathBuf,
    pub reason: String,
}

fn unavailable<E>(_: E) -> Error {
    Error::new(ErrorKind::Unavailable)
}

fn ensure_directory(path: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(unavailable)
}

fn ensure_layout(root: &Path) -> Result<()> {
    ensure_directory(root)?;
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).map_err(unavailable)?;
    for name in [
        "records",
        "tombstones",
        "candidates",
        "candidates/archive",
        "history",
    ] {
        ensure_directory(&root.join(name))?;
    }
    fsops::open_dir_no_follow(&root.join("candidates/archive")).map_err(unavailable)?;
    Ok(())
}

/// Takes the exclusive store lock, retrying every 10 ms until `timeout`
/// elapses. A zero timeout makes one attempt.
fn acquire(root: &Path, timeout: Duration) -> Result<Flock<File>> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(root.join(".lock"))
        .map_err(unavailable)?;
    let deadline = Instant::now() + timeout;
    loop {
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(lock) => return Ok(lock),
            Err((returned, Errno::EWOULDBLOCK)) if Instant::now() < deadline => {
                file = returned;
                std::thread::sleep(LOCK_RETRY);
            }
            Err((_, Errno::EWOULDBLOCK)) => return Err(Error::new(ErrorKind::Busy)),
            Err(_) => return Err(Error::new(ErrorKind::Unavailable)),
        }
    }
}

/// Publishes `content` at `path` through a temporary file in the same
/// directory and an atomic rename.
fn publish_path(path: &Path, content: &str) -> Result<()> {
    let (parent, name) = fsops::open_parent(path).map_err(unavailable)?;
    let temp_name = format!(
        ".{name}.{}.tmp",
        otto_platform::random::random_hex::<8>().map_err(unavailable)?
    );
    fsops::publish_file(
        &parent,
        &Publish {
            name,
            temp: &temp_name,
            permissions: 0o600,
            mode: PublishMode::Replace,
        },
        content.as_bytes(),
        &PosixPublish,
    )
    .map_err(|error| {
        Error::new(if error.committed {
            ErrorKind::CommitUnknown
        } else {
            ErrorKind::Unavailable
        })
    })
}

fn publish_at(root: &Path, dir: &str, id: &str, extension: &str, content: &str) -> Result<()> {
    publish_path(&root.join(dir).join(format!("{id}.{extension}")), content)
}

fn remove_if_present(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Error::new(ErrorKind::Unavailable)),
    }
}

fn check_identity_ids(
    guard: &dyn ContentGuard,
    database_id: &str,
    user_scope_id: &str,
) -> Result<()> {
    for id in [database_id, user_scope_id] {
        if !valid_file_id(id) {
            return Err(crate::memory::invalid_request("database ID"));
        }
    }
    guard.check(&GuardInput {
        fields: vec![
            GuardField {
                name: "database ID".into(),
                value: database_id.to_string(),
                opaque: true,
            },
            GuardField {
                name: "user scope ID".into(),
                value: user_scope_id.to_string(),
                opaque: true,
            },
        ],
    })
}

/// One consistent reading of the directory.
pub(super) struct Snapshot {
    /// Active records after duplicate-key resolution, ordered by id.
    pub records: Vec<Record>,
    pub tombstones: Vec<Tombstone>,
    pub candidates: Vec<Candidate>,
    pub invalid: Vec<InvalidFile>,
}

impl Snapshot {
    pub fn record(&self, scope: &Scope, id: &str) -> Option<&Record> {
        self.records
            .iter()
            .find(|record| record.id == id && &record.scope == scope)
    }

    pub fn tombstone(&self, scope: &Scope, id: &str) -> Option<&Tombstone> {
        self.tombstones
            .iter()
            .find(|tombstone| tombstone.id == id && &tombstone.scope == scope)
    }

    pub fn candidate(&self, scope: &Scope, id: &str) -> Option<&Candidate> {
        self.candidates
            .iter()
            .find(|candidate| candidate.id == id && &candidate.proposed.scope == scope)
    }

    pub(crate) fn is_invalid(&self, path: &Path) -> bool {
        self.invalid.iter().any(|file| file.path == path)
    }
}

/// One open memory directory.
pub struct FileStore {
    root: PathBuf,
    guard: Box<dyn ContentGuard>,
    busy_timeout: Duration,
    database_id: String,
    user_scope: Scope,
    closed: AtomicBool,
}

impl FileStore {
    /// Opens `root`, creating its layout and identity when absent, and removes
    /// record files whose id has a tombstone (left by an interrupted forget).
    /// Archives decided candidates that an interrupted archive left in the active
    /// directory, while holding the same store lock.
    pub fn open(root: &Path, options: MemoryOptions) -> Result<Self> {
        ensure_layout(root)?;
        let lock = acquire(root, options.busy_timeout)?;
        let identity_path = root.join("identity.json");
        let identity = match std::fs::read_to_string(&identity_path) {
            Ok(content) => serde_json::from_str::<IdentityWire>(&content)
                .map_err(|_| Error::new(ErrorKind::Corrupt))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let ids = crate::memory::generate_distinct_ids(2, options.new_id.as_ref())?;
                let identity = IdentityWire {
                    database_id: ids[0].clone(),
                    user_scope_id: ids[1].clone(),
                };
                check_identity_ids(
                    options.guard.as_ref(),
                    &identity.database_id,
                    &identity.user_scope_id,
                )?;
                publish_path(&root.join("identity.json"), &identity.encode())?;
                identity
            }
            Err(_) => return Err(Error::new(ErrorKind::Unavailable)),
        };
        check_identity_ids(
            options.guard.as_ref(),
            &identity.database_id,
            &identity.user_scope_id,
        )?;
        let store = Self {
            root: root.to_path_buf(),
            guard: options.guard,
            busy_timeout: options.busy_timeout,
            database_id: identity.database_id,
            user_scope: Scope::new(crate::memory::NAMESPACE_USER, identity.user_scope_id),
            closed: AtomicBool::new(false),
        };
        let snapshot = store.snapshot_raw()?;
        for tombstone in &snapshot.tombstones {
            remove_if_present(&store.path("records", &tombstone.id, "md"))?;
        }
        store.recover_history(&snapshot)?;
        store.archive_decided_candidates(&snapshot)?;
        let mut recovered = store.snapshot_raw()?;
        store.reconcile_evidence(&mut recovered)?;
        store.refresh_workspace_indexes(&recovered)?;
        drop(lock);
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The files the store skipped, ordered by path.
    pub(crate) fn invalid_files(&self) -> Result<Vec<InvalidFile>> {
        Ok(self.snapshot()?.invalid)
    }

    pub fn identity(&self) -> Result<StoreIdentity> {
        self.ensure_open()?;
        Ok(StoreIdentity {
            database_id: self.database_id.clone(),
            user_scope: self.user_scope.clone(),
            schema_version: SCHEMA_VERSION,
        })
    }

    pub fn guard(&self) -> &dyn ContentGuard {
        self.guard.as_ref()
    }

    pub fn close(&self) -> Result<()> {
        self.closed.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn ensure_open(&self) -> Result<()> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(Error::new(ErrorKind::Closed));
        }
        Ok(())
    }

    fn path(&self, dir: &str, id: &str, extension: &str) -> PathBuf {
        self.root.join(dir).join(format!("{id}.{extension}"))
    }

    /// Runs `body` holding the exclusive store lock, against a snapshot read
    /// after the lock was taken.
    fn write<T>(&self, body: impl FnOnce(&Snapshot) -> Result<T>) -> Result<T> {
        self.ensure_open()?;
        let _lock = acquire(&self.root, self.busy_timeout)?;
        let mut snapshot = self.snapshot_raw()?;
        self.reconcile_evidence(&mut snapshot)?;
        let result = body(&snapshot)?;
        self.snapshot_raw()
            .and_then(|mut after| {
                self.reconcile_evidence(&mut after)?;
                self.refresh_workspace_indexes(&after)
            })
            .map_err(|_| Error::new(ErrorKind::CommitUnknown))?;
        Ok(result)
    }

    fn put_record(&self, record: &Record) -> Result<()> {
        self.invalidate_workspace_index(&record.scope)?;
        publish_at(
            &self.root,
            "records",
            &record.id,
            "md",
            &encode_record_file(record)?,
        )
    }

    fn put_tombstone(&self, tombstone: &Tombstone) -> Result<()> {
        self.invalidate_workspace_index(&tombstone.scope)?;
        publish_at(
            &self.root,
            "tombstones",
            &tombstone.id,
            "json",
            &encode_tombstone_file(tombstone)?,
        )
    }

    fn put_candidate(&self, candidate: &Candidate) -> Result<()> {
        publish_at(
            &self.root,
            "candidates",
            &candidate.id,
            "json",
            &encode_candidate_file(candidate)?,
        )?;
        if candidate.state != crate::memory::CandidateState::Pending {
            self.archive_candidate(candidate)?;
        }
        Ok(())
    }

    fn snapshot(&self) -> Result<Snapshot> {
        self.snapshot_inner(None)
    }

    fn snapshot_inner(
        &self,
        observer: Option<&otto_core::agent::memory::MemoryObserver>,
    ) -> Result<Snapshot> {
        self.ensure_open()?;
        let snapshot = self.snapshot_raw()?;
        let timing = observer.map(|observe| (observe, std::time::Instant::now()));
        let result = self.reconcile_snapshot(snapshot);
        if let Some((observe, start)) = timing {
            use otto_core::agent::memory::{MemoryOutcome, MemoryStage};
            let outcome = match &result {
                Ok((_, true)) => MemoryOutcome::Written,
                Ok((_, false)) => MemoryOutcome::Unchanged,
                Err(_) => MemoryOutcome::Failure,
            };
            observe(MemoryStage::Reconcile, outcome, Some(start.elapsed()));
        }
        result.map(|(snapshot, _)| snapshot)
    }

    fn reconcile_snapshot(&self, snapshot: Snapshot) -> Result<(Snapshot, bool)> {
        if !evidence::needs_reconcile(&snapshot)? {
            return Ok((snapshot, false));
        }
        let _lock = acquire(&self.root, self.busy_timeout)?;
        let mut snapshot = self.snapshot_raw()?;
        let records_written = self.reconcile_evidence(&mut snapshot)?;
        let indexes_written = self.refresh_workspace_indexes(&snapshot)?;
        Ok((snapshot, records_written || indexes_written))
    }

    fn snapshot_raw(&self) -> Result<Snapshot> {
        self.ensure_open()?;
        let mut invalid = Vec::new();
        let tombstones = self.read_entries("tombstones", "json", &parse_tombstone, &mut invalid)?;
        let guard = self.guard.as_ref();
        let found = self.read_entries(
            "records",
            "md",
            &|id, content| {
                let record = parse_record(id, content)?;
                guard_record(guard, &record).map_err(|error| error.to_string())?;
                Ok(record)
            },
            &mut invalid,
        )?;
        let candidates = self.read_entries(
            "candidates",
            "json",
            &|id, content| {
                let candidate = parse_candidate(id, content)?;
                guard_candidate(guard, &candidate).map_err(|error| error.to_string())?;
                Ok(candidate)
            },
            &mut invalid,
        )?;

        let records = Self::resolve_records(found, &tombstones, &mut invalid, &self.root);
        invalid.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(Snapshot {
            records,
            tombstones,
            candidates,
            invalid,
        })
    }

    fn resolve_records(
        mut found: Vec<Record>,
        tombstones: &[Tombstone],
        invalid: &mut Vec<InvalidFile>,
        root: &Path,
    ) -> Vec<Record> {
        let deleted: std::collections::BTreeSet<_> = tombstones.iter().map(|row| &row.id).collect();
        found.retain(|record| !deleted.contains(&record.id));
        // Duplicate active (scope, kind, non-empty key): the later updated_at
        // wins, then the larger id; the others are reported.
        let mut winners: BTreeMap<(Scope, String, String), usize> = BTreeMap::new();
        for (index, record) in found.iter().enumerate() {
            if record.key.is_empty() || record.state() != RecordState::Active {
                continue;
            }
            let key = (
                record.scope.clone(),
                record.kind.clone(),
                record.key.clone(),
            );
            match winners.get(&key) {
                Some(&best)
                    if (found[best].updated_at, &found[best].id)
                        >= (record.updated_at, &record.id) => {}
                _ => {
                    winners.insert(key, index);
                }
            }
        }
        let mut records = Vec::with_capacity(found.len());
        for (index, record) in found.iter().enumerate() {
            let key = (
                record.scope.clone(),
                record.kind.clone(),
                record.key.clone(),
            );
            match winners.get(&key) {
                Some(&winner)
                    if winner != index
                        && !record.key.is_empty()
                        && record.state() == RecordState::Active =>
                {
                    invalid.push(InvalidFile {
                        path: root.join("records").join(format!("{}.md", record.id)),
                        reason: format!("duplicate key, superseded by record {}", found[winner].id),
                    });
                }
                _ => records.push(record.clone()),
            }
        }
        records
    }

    /// Reads and parses every `*.<extension>` file of `dir`, ordered by id.
    /// A file that cannot be read or parsed is recorded in `invalid`.
    fn read_entries<T>(
        &self,
        dir: &str,
        extension: &str,
        parse: &dyn Fn(&str, &str) -> std::result::Result<T, String>,
        invalid: &mut Vec<InvalidFile>,
    ) -> Result<Vec<T>> {
        let suffix = format!(".{extension}");
        let listing = std::fs::read_dir(self.root.join(dir)).map_err(unavailable)?;
        let mut out: Vec<(String, T)> = Vec::new();
        for entry in listing {
            let entry = entry.map_err(unavailable)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Some(stem) = name.strip_suffix(&suffix) else {
                continue;
            };
            let path = entry.path();
            let mut reject = |reason: &str| {
                invalid.push(InvalidFile {
                    path: path.clone(),
                    reason: reason.to_string(),
                });
            };
            if !valid_file_id(stem) {
                reject("file name is not a valid id");
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_file() => {}
                Ok(_) => {
                    reject("not a regular file");
                    continue;
                }
                Err(_) => continue,
            }
            let mut bytes = Vec::new();
            let read = File::open(&path)
                .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes));
            match read {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    reject("file cannot be read");
                    continue;
                }
            }
            if bytes.len() as u64 > MAX_FILE_BYTES {
                reject("file is larger than 128 KiB");
                continue;
            }
            let Ok(content) = String::from_utf8(bytes) else {
                reject("file is not UTF-8");
                continue;
            };
            match parse(stem, &content) {
                Ok(value) => out.push((stem.to_string(), value)),
                Err(reason) => reject(&reason),
            }
        }
        out.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(out.into_iter().map(|(_, value)| value).collect())
    }

    /// Checks that `id` is usable as a file stem.
    fn file_id(id: &str, what: &str) -> Result<()> {
        if valid_file_id(id) && id.len() <= MAX_ID_BYTES {
            Ok(())
        } else {
            Err(crate::memory::invalid_request(what))
        }
    }
}

impl crate::memory::MemoryStore for FileStore {
    fn refresh_indexes(&self) -> Result<()> {
        let _lock = acquire(&self.root, self.busy_timeout)?;
        let mut snapshot = self.snapshot_raw()?;
        self.reconcile_evidence(&mut snapshot)?;
        self.refresh_workspace_indexes(&snapshot).map(|_| ())
    }
    fn directory(&self) -> Option<&Path> {
        Some(self.root())
    }

    fn identity(&self) -> Result<StoreIdentity> {
        FileStore::identity(self)
    }

    fn close(&self) -> Result<()> {
        FileStore::close(self)
    }

    fn get(&self, reference: &crate::memory::RecordRef) -> Result<Record> {
        FileStore::get(self, reference)
    }

    fn get_by_key(&self, key: &crate::memory::RecordKey) -> Result<Record> {
        FileStore::get_by_key(self, key)
    }

    fn list(&self, request: &crate::memory::ListRequest) -> Result<crate::memory::RecordPage> {
        FileStore::list(self, request)
    }

    fn workspace_inventory(
        &self,
        request: &crate::memory::ListRequest,
        selected: &[crate::memory::RecordRef],
    ) -> Result<(
        crate::memory::RecordPage,
        Vec<otto_core::agent::memory::RecordLifecycle>,
    )> {
        FileStore::workspace_inventory(self, request, selected)
    }

    fn workspace_detail(
        &self,
        reference: &crate::memory::RecordRef,
        revision: &str,
    ) -> Result<Option<String>> {
        FileStore::workspace_detail(self, reference, revision)
    }

    fn get_tombstone(&self, reference: &crate::memory::RecordRef) -> Result<Tombstone> {
        FileStore::get_tombstone(self, reference)
    }

    fn get_candidate(&self, reference: &crate::memory::CandidateRef) -> Result<Candidate> {
        FileStore::get_candidate(self, reference)
    }

    fn list_candidates(
        &self,
        request: &crate::memory::CandidateListRequest,
    ) -> Result<crate::memory::CandidatePage> {
        FileStore::list_candidates(self, request)
    }

    fn retrieve(
        &self,
        request: &crate::memory::RetrievalRequest,
    ) -> Result<crate::memory::RetrievalResult> {
        FileStore::retrieve(self, request)
    }

    fn recall(
        &self,
        request: &crate::memory::RetrievalRequest,
        observer: Option<&otto_core::agent::memory::MemoryObserver>,
    ) -> Result<crate::memory::RecallRetrieval> {
        FileStore::recall(self, request, observer)
    }

    fn upsert_within_standing_budget(
        &self,
        request: &crate::memory::UpsertRequest,
    ) -> Result<Record> {
        FileStore::upsert_within_standing_budget(self, request)
    }

    fn standing_usage(
        &self,
        user_scope: &Scope,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<crate::memory::StandingUsage> {
        FileStore::standing_usage(self, user_scope, now)
    }

    fn standing_records(
        &self,
        user_scope: &Scope,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Result<Vec<Record>> {
        FileStore::standing_records(self, user_scope, now)
    }

    fn forget(
        &self,
        request: &crate::memory::StoreForgetRequest,
    ) -> Result<crate::memory::ForgetOutcome> {
        FileStore::forget(self, request)
    }

    fn history(
        &self,
        reference: &crate::memory::RecordRef,
    ) -> Result<crate::memory::RecordHistory> {
        FileStore::history(self, reference)
    }

    fn restore(&self, request: &crate::memory::StoreRestoreRequest) -> Result<Record> {
        FileStore::restore(self, request)
    }

    fn set_state(&self, request: &crate::memory::StoreSetStateRequest) -> Result<Record> {
        FileStore::set_state(self, request)
    }

    fn verify(&self, request: &crate::memory::StoreVerifyRequest) -> Result<Record> {
        FileStore::verify(self, request)
    }

    fn review_within_standing_budget(
        &self,
        request: &crate::memory::StoreReviewRequest,
    ) -> Result<crate::memory::ReviewResult> {
        FileStore::review_within_standing_budget(self, request)
    }

    fn propose(&self, candidates: &[Candidate]) -> Result<Vec<Candidate>> {
        FileStore::propose(self, candidates)
    }

    fn check_proposals(&self, candidates: &[Candidate]) -> Result<()> {
        FileStore::check_proposals(self, candidates)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod testsupport {
    use chrono::{DateTime, TimeZone, Utc};

    use super::*;

    /// Opens a store in a fresh temporary directory, returning both so the
    /// directory outlives the store.
    pub fn open_temp() -> (tempfile::TempDir, FileStore) {
        let directory = tempfile::tempdir().expect("temp dir");
        let store = FileStore::open(&directory.path().join("memory"), MemoryOptions::default())
            .expect("open store");
        (directory, store)
    }

    /// A fixed instant `second` seconds after 2026-03-01T12:00:00Z.
    pub fn at(second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 1, 12, 0, 0).unwrap()
            + chrono::Duration::seconds(second.into())
    }

    /// A valid new record (revision 0), as a caller would submit it.
    pub fn sample_record(id: &str, scope: &Scope, key: &str, text: &str) -> Record {
        Record {
            id: id.to_string(),
            scope: scope.clone(),
            kind: "preference".to_string(),
            key: key.to_string(),
            text: text.to_string(),
            labels: vec!["style".to_string()],
            source: crate::memory::Provenance {
                origin: Some(crate::memory::Origin::Human),
                ..crate::memory::Provenance::default()
            },
            confidence: 0.5,
            revision: 0,
            created_at: at(0),
            updated_at: at(0),
            ..Record::default()
        }
    }
}
