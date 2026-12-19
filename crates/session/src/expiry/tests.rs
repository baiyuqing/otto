use super::*;
use std::fs::{self, FileTimes};
use std::os::unix::fs::symlink;
use tempfile::TempDir;

pub(super) const WORKSPACE: &str = "0123456789abcdef0123456789abcdef";
pub(super) const ROOT_ID: &str = "11111111111111111111111111111111";
pub(super) const CHILD_ID: &str = "22222222222222222222222222222222";
pub(super) const OTHER_ID: &str = "33333333333333333333333333333333";
pub(super) const SEGMENT: &str = "0000000000000001.aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.jsonl";

pub(super) struct Fixture {
    pub(super) root: TempDir,
    pub(super) workspace: PathBuf,
    pub(super) now: SystemTime,
}

impl Fixture {
    pub(super) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join(WORKSPACE);
        fs::create_dir_all(workspace.join("archive")).unwrap();
        Self {
            root,
            workspace,
            now: SystemTime::now(),
        }
    }

    pub(super) fn active(&self) -> PathBuf {
        self.workspace.join(format!("{ROOT_ID}.jsonl"))
    }

    pub(super) fn journal(&self, path: &Path, id: &str, parent: Option<&Path>) {
        let mut header = serde_json::json!({
            "type": "session", "version": 3, "id": id,
            "timestamp": "2020-01-01T00:00:00Z", "cwd": "/synthetic-workspace",
        });
        if let Some(parent) = parent {
            header["parentSession"] = serde_json::json!(parent);
        }
        fs::write(path, format!("{header}\n")).unwrap();
    }

    pub(super) fn child(&self, journal: &Path, original_parent: &Path) -> PathBuf {
        let dir = journal.with_extension("");
        fs::create_dir(&dir).unwrap();
        let child = dir.join(format!("t1-{CHILD_ID}.jsonl"));
        self.journal(&child, CHILD_ID, Some(original_parent));
        child
    }

    pub(super) fn age(&self, path: &Path) {
        self.touch(path, self.now - RETENTION);
    }

    pub(super) fn touch(&self, path: &Path, time: SystemTime) {
        File::open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(time))
            .unwrap();
    }

    pub(super) fn run(&self) -> ExpiryReport {
        expire_session_families(self.root.path(), self.now).unwrap()
    }
}

/// Runs expiry until `done` holds for its report or `SESSION_LOCK_SPAWN_GRACE`
/// ends, and returns the last report.
///
/// Call it right after this test closes a locked journal descriptor. While
/// another test in this process spawns a child, the child holds a copy of
/// every descriptor until `exec` closes the `CLOEXEC` ones, so the closed
/// descriptor's `flock` stays held. Expiry takes each lock once, without the
/// grace that `fsops::lock_exclusive` applies, and in that window reports the
/// family as skipped or failed. A family that stays locked for the whole grace
/// is returned unexpired and fails the caller's assertion.
///
/// A run that hits such a lock changes nothing: the family is skipped before
/// it is claimed (`expiry.rs`, the `Err(_) => report.skipped` arm), so the
/// next run sees the same state.
pub(super) fn expire_until(
    root: &Path,
    now: SystemTime,
    done: impl Fn(&ExpiryReport) -> bool,
) -> ExpiryReport {
    let deadline = std::time::Instant::now() + fsops::SESSION_LOCK_SPAWN_GRACE;
    loop {
        let report = expire_session_families(root, now).unwrap();
        if done(&report) || std::time::Instant::now() >= deadline {
            return report;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// [`expire_until`] a family is removed.
pub(super) fn expire_after_release(root: &Path, now: SystemTime) -> ExpiryReport {
    expire_until(root, now, |report| report.expired > 0)
}

#[test]
fn expires_exact_boundary_with_nested_children_and_sidecars() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    let inbox = journal.with_extension("inbox.json");
    fs::write(&inbox, "[]").unwrap();
    let child = fx.child(&journal, &journal);
    let grandchild_dir = child.with_extension("");
    fs::create_dir(&grandchild_dir).unwrap();
    let grandchild = grandchild_dir.join(format!("t2-{OTHER_ID}.jsonl"));
    fx.journal(&grandchild, OTHER_ID, Some(&child));
    let events = child.with_extension("events");
    fs::create_dir(&events).unwrap();
    fs::write(events.join(SEGMENT), "synthetic segment").unwrap();
    let unrelated = fx.workspace.join("independent.jsonl");
    fs::write(&unrelated, "leave me").unwrap();
    for member in [
        &journal,
        &inbox,
        &child,
        &grandchild,
        &grandchild_dir,
        &events,
        &events.join(SEGMENT),
        &journal.with_extension(""),
    ] {
        fx.age(member);
    }
    assert_eq!(
        fx.run(),
        ExpiryReport {
            expired: 1,
            skipped: 0,
            failed: 0
        }
    );
    assert!(!journal.exists() && !inbox.exists() && !journal.with_extension("").exists());
    assert_eq!(fs::read_to_string(unrelated).unwrap(), "leave me");
    assert_eq!(fx.run(), ExpiryReport::default());
}

#[test]
fn archived_children_keep_the_active_parent_link() {
    let fx = Fixture::new();
    let live = fx.active();
    let journal = fx.workspace.join("archive").join(live.file_name().unwrap());
    fx.journal(&journal, ROOT_ID, None);
    let child = fx.child(&journal, &live);
    for member in [&journal, &child, &journal.with_extension("")] {
        fx.age(member);
    }
    assert_eq!(fx.run().expired, 1);
    assert!(!journal.exists() && !journal.with_extension("").exists());
}

#[test]
fn recent_or_future_member_keeps_family() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fx.age(&journal);
    let child = fx.child(&journal, &journal);
    fx.age(&journal.with_extension(""));
    for modified in [fx.now, fx.now + RETENTION] {
        fx.touch(&child, modified);
        assert_eq!(fx.run().skipped, 1);
        assert!(child.exists() && journal.exists());
    }
}

#[test]
fn normal_writer_lock_blocks_expiry_on_either_journal() {
    use otto_fs::files::JournalFile;

    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    let child = fx.child(&journal, &journal);
    for member in [&journal, &child, &journal.with_extension("")] {
        fx.age(member);
    }
    for member in [&journal, &child] {
        let owner = File::open(member).unwrap();
        owner.lock_exclusive().unwrap();
        assert_eq!(fx.run().skipped, 1);
        assert!(child.exists() && journal.exists());
    }
    assert_eq!(expire_after_release(fx.root.path(), fx.now).expired, 1);
}

#[test]
fn expiry_requires_clean_release_then_recovers_a_claim_after_partial_removal() {
    for archived in [false, true] {
        let fx = Fixture::new();
        let live = fx.active();
        let journal = if archived {
            fx.workspace.join("archive").join(live.file_name().unwrap())
        } else {
            live.clone()
        };
        fx.journal(&journal, ROOT_ID, None);
        let child = fx.child(&journal, &live);
        let original = fs::read(&journal).unwrap();
        let original_child = fs::read(&child).unwrap();
        crate::lease::create_lease_dir(&journal, 60).unwrap();
        let (owner, _) = crate::lease::Lease::acquire(&journal).unwrap();
        // Advance the retention clock, not the keeper's clock: even the real
        // lease metadata appears old, while its writer remains live.
        let now = SystemTime::now() + RETENTION + Duration::from_secs(60);
        assert_eq!(
            expire_session_families(fx.root.path(), now)
                .unwrap()
                .skipped,
            1
        );
        owner.release().unwrap();
        crate::lease::create_lease_dir(&child, 60).unwrap();
        let (child_owner, _) = crate::lease::Lease::acquire(&child).unwrap();
        assert_eq!(
            expire_session_families(fx.root.path(), now)
                .unwrap()
                .skipped,
            1
        );
        child_owner.release().unwrap();
        let dir = fsops::open_dir_no_follow(journal.parent().unwrap()).unwrap();
        let candidate = Candidate {
            dir: &dir,
            id: ROOT_ID,
            live_journal: &live,
            cutoff: now - RETENTION,
        };
        let family = candidate.scan(&names(&dir).unwrap()).unwrap();
        let locks = candidate.lock(&family).unwrap();
        claim::publish(&dir, ROOT_ID, &family).unwrap();
        // An interrupted collector unlinked one lease member and dropped all locks.
        fs::remove_file(journal.with_extension("lease").join("heartbeat")).unwrap();
        drop(locks);
        assert!(crate::lease::Lease::acquire(&journal).is_err());
        assert!(crate::lease::Lease::acquire(&child).is_err());
        let lock = File::open(&child).unwrap();
        // The locks dropped above can still be held by a child another test
        // is spawning; `lock_exclusive` retries for the spawn grace.
        fsops::lock_exclusive(&lock).unwrap();
        // The workspace gate and journal locks dropped above can likewise
        // still be held by a spawning child; expiry then skips the family
        // instead of trying the recovery this lock makes fail.
        assert_eq!(
            expire_until(fx.root.path(), now, |report| report.failed > 0).failed,
            1
        );
        assert_eq!(fs::read(&journal).unwrap(), original);
        assert_eq!(fs::read(&child).unwrap(), original_child);
        drop(lock);
        assert_eq!(expire_after_release(fx.root.path(), now).expired, 1);
        assert!(!journal.exists() && !child.exists() && !claimed(&journal).unwrap());
    }
}

#[test]
fn recovery_does_not_follow_a_replaced_inode_or_require_a_surviving_journal() {
    let fx = Fixture::new();
    let path = fx.active();
    fx.journal(&path, ROOT_ID, None);
    crate::lease::create_lease_dir(&path, 60).unwrap();
    let (owner, _) = crate::lease::Lease::acquire(&path).unwrap();
    owner.release().unwrap();
    let now = SystemTime::now() + RETENTION + Duration::from_secs(60);
    let dir = fsops::open_dir_no_follow(&fx.workspace).unwrap();
    let candidate = Candidate {
        dir: &dir,
        id: ROOT_ID,
        live_journal: &path,
        cutoff: now - RETENTION,
    };
    let family = candidate.scan(&names(&dir).unwrap()).unwrap();
    let locks = candidate.lock(&family).unwrap();
    claim::publish(&dir, ROOT_ID, &family).unwrap();
    drop(locks);
    let held = File::open(&path).unwrap();
    fs::remove_file(&path).unwrap();
    fx.journal(&path, ROOT_ID, None);
    assert_eq!(
        expire_session_families(fx.root.path(), now).unwrap().failed,
        1
    );
    assert!(path.exists() && claimed(&path).unwrap());
    drop(held);
    fs::remove_file(&path).unwrap();
    assert_eq!(expire_after_release(fx.root.path(), now).expired, 1);
    assert!(!path.with_extension("lease").exists() && !claimed(&path).unwrap());
}

#[test]
fn fenced_artifacts_require_the_recorded_epoch_and_journal_identity() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    crate::lease::create_lease_dir(&journal, 60).unwrap();
    for _ in 0..2 {
        let (owner, _) = crate::lease::Lease::acquire(&journal).unwrap();
        owner.release().unwrap();
    }
    let lease = journal.with_extension("lease");
    let copy = lease.join("fenced-1.jsonl");
    let segment = lease.join(format!("fenced-1.{SEGMENT}"));
    fx.journal(&copy, OTHER_ID, None);
    fs::write(&segment, "synthetic event").unwrap();
    let now = SystemTime::now() + RETENTION + Duration::from_secs(60);
    let run = || expire_session_families(fx.root.path(), now).unwrap();
    assert_eq!(run().skipped, 1);
    fx.journal(&copy, ROOT_ID, None);
    for path in [&copy, &segment] {
        let file = File::open(path).unwrap();
        fsops::lock_exclusive(&file).unwrap();
        assert_eq!(run().skipped, 1);
    }
    let unknown = lease.join("fenced-99.jsonl");
    fx.journal(&unknown, ROOT_ID, None);
    assert_eq!(run().skipped, 1);
    fs::remove_file(&unknown).unwrap();
    let gate = writer_gate(&journal).unwrap();
    assert_eq!(run().skipped, 1);
    drop(gate);
    assert_eq!(expire_after_release(fx.root.path(), now).expired, 1);
    assert!(!lease.exists() && !journal.exists());
}

#[test]
fn managed_unknown_and_split_families_are_left_intact() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fx.age(&journal);
    let lease = journal.with_extension("lease");
    fs::create_dir(&lease).unwrap();
    assert_eq!(fx.run().skipped, 1);
    assert!(lease.exists());
    fs::remove_dir(lease).unwrap();
    let unknown = journal.with_extension("unknown");
    fs::write(&unknown, "leave me").unwrap();
    assert_eq!(fx.run().skipped, 1);
    fs::remove_file(unknown).unwrap();
    let split = fx
        .workspace
        .join("archive")
        .join(format!("{ROOT_ID}.inbox.json"));
    fs::write(&split, "[]").unwrap();
    assert_eq!(fx.run().skipped, 1);
    assert!(journal.exists() && split.exists());
}

#[test]
fn rejects_symlinks_hard_links_and_unknown_children_without_removing_anything() {
    let fx = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("target");
    fs::write(&target, "safe").unwrap();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fx.age(&journal);
    let sidecar = journal.with_extension("inbox.json");
    symlink(&target, &sidecar).unwrap();
    assert_eq!(fx.run().skipped, 1);
    assert_eq!(fs::read_link(&sidecar).unwrap(), target);
    fs::remove_file(&sidecar).unwrap();
    fs::hard_link(&target, &sidecar).unwrap();
    fx.age(&sidecar);
    assert_eq!(fx.run().skipped, 1);
    fs::remove_file(&sidecar).unwrap();
    let child = fx.child(&journal, &journal);
    let unknown = journal.with_extension("").join("not-a-session");
    fs::write(&unknown, "leave me").unwrap();
    fx.age(&child);
    fx.age(&journal.with_extension(""));
    assert_eq!(fx.run().skipped, 1);
    assert!(journal.exists() && child.exists() && unknown.exists());
    assert_eq!(fs::read_to_string(&target).unwrap(), "safe");
}

#[test]
fn inventory_detects_replacement_and_new_sidecar_after_lock() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fx.age(&journal);
    let dir = fsops::open_dir_no_follow(&fx.workspace).unwrap();
    let candidate = Candidate {
        dir: &dir,
        id: ROOT_ID,
        live_journal: &journal,
        cutoff: fx.now - RETENTION,
    };
    let initial = candidate.scan(&names(&dir).unwrap()).unwrap();
    let _locks = candidate.lock(&initial).unwrap();
    let sidecar = journal.with_extension("inbox.json");
    fs::write(&sidecar, "[]").unwrap();
    fx.age(&sidecar);
    assert_ne!(candidate.scan(&names(&dir).unwrap()).unwrap(), initial);
    fs::remove_file(sidecar).unwrap();
    fs::rename(&journal, fx.workspace.join("saved")).unwrap();
    fx.journal(&journal, ROOT_ID, None);
    fx.age(&journal);
    assert_ne!(candidate.scan(&names(&dir).unwrap()).unwrap(), initial);
}

#[test]
fn root_and_case_aliases_are_not_followed() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fx.age(&journal);
    let outside = tempfile::tempdir().unwrap();
    let link = outside.path().join("link");
    symlink(fx.root.path(), &link).unwrap();
    assert!(expire_session_families(&link.join("."), fx.now).is_err());
    assert!(journal.exists());
    let alias = journal.with_extension("LEASE");
    fs::create_dir(&alias).unwrap();
    assert_eq!(fx.run().skipped, 1);
    assert!(journal.exists() && alias.exists());
}

#[test]
fn missing_root_is_a_noop_and_malformed_journal_is_not_deleted() {
    let fx = Fixture::new();
    assert_eq!(
        expire_session_families(&fx.root.path().join("missing"), fx.now).unwrap(),
        ExpiryReport::default()
    );
    let journal = fx.active();
    fs::write(&journal, "not a journal\n").unwrap();
    fx.age(&journal);
    assert_eq!(fx.run().skipped, 1);
    assert!(journal.exists());
}
