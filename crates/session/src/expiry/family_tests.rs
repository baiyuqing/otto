//! Expiry boundaries: header size, child depth, workspace keys, child names,
//! family name matching, unopenable workspaces, workspace identity, and the
//! claim a managed family publishes before removal.

use super::tests::*;
use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

/// A retention clock one minute past the retention window from now, so
/// every file this test writes is old enough without changing its mtime.
fn later() -> SystemTime {
    SystemTime::now() + RETENTION + Duration::from_secs(60)
}

fn run_at(fx: &Fixture, now: SystemTime) -> ExpiryReport {
    expire_session_families(fx.root.path(), now).unwrap()
}

const EXPIRED_ONE: ExpiryReport = ExpiryReport {
    expired: 1,
    skipped: 0,
    failed: 0,
};

const SKIPPED_ONE: ExpiryReport = ExpiryReport {
    expired: 0,
    skipped: 1,
    failed: 0,
};

/// Writes a journal whose header line, including its `\n`, is exactly
/// `line_len` bytes long; the `cwd` value is padded to reach that length.
fn journal_with_header_len(path: &Path, id: &str, line_len: usize) {
    let header = |cwd: &str| {
        serde_json::json!({
            "type": "session", "version": 3, "id": id,
            "timestamp": "2020-01-01T00:00:00Z", "cwd": cwd,
        })
        .to_string()
    };
    let base = header("/w").len() + 1;
    let cwd = format!("/w{}", "a".repeat(line_len - base));
    let line = format!("{}\n", header(&cwd));
    assert_eq!(line.len(), line_len);
    fs::write(path, line).unwrap();
}

#[test]
fn a_header_of_up_to_64_kib_is_read_and_a_longer_one_is_skipped() {
    let fx = Fixture::new();
    let journal = fx.active();
    journal_with_header_len(&journal, ROOT_ID, 64 * 1024 + 1);
    assert_eq!(run_at(&fx, later()), SKIPPED_ONE);
    assert!(journal.exists());
    journal_with_header_len(&journal, ROOT_ID, 64 * 1024);
    assert_eq!(expire_after_release(fx.root.path(), later()), EXPIRED_ONE);
    assert!(!journal.exists());
}

/// Creates `levels` nested child sessions under `journal`, each linked to
/// the journal one level up, and returns the deepest child journal.
fn child_chain(fx: &Fixture, journal: &Path, levels: usize) -> PathBuf {
    let mut parent = journal.to_path_buf();
    for _ in 0..levels {
        parent = fx.child(&parent, &parent.clone());
    }
    parent
}

#[test]
fn children_nest_at_most_eight_levels_deep() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    let deepest = child_chain(&fx, &journal, 8);
    assert_eq!(expire_after_release(fx.root.path(), later()), EXPIRED_ONE);
    assert!(!journal.exists() && !deepest.exists());

    fx.journal(&journal, ROOT_ID, None);
    let deepest = child_chain(&fx, &journal, 9);
    assert_eq!(run_at(&fx, later()), SKIPPED_ONE);
    assert!(journal.exists() && deepest.exists());
}

#[test]
fn only_16_or_32_hex_digit_directories_are_workspaces() {
    let fx = Fixture::new();
    let mut kept = Vec::new();
    for key in ["z".repeat(32), "0123456789abcdef0123".to_string()] {
        let dir = fx.root.path().join(key);
        fs::create_dir(&dir).unwrap();
        let journal = dir.join(format!("{ROOT_ID}.jsonl"));
        fx.journal(&journal, ROOT_ID, None);
        kept.push(journal);
    }
    assert_eq!(run_at(&fx, later()), ExpiryReport::default());
    assert!(kept.iter().all(|journal| journal.exists()));

    let short = fx.root.path().join("0123456789ABCDEF");
    fs::create_dir(&short).unwrap();
    let journal = short.join(format!("{ROOT_ID}.jsonl"));
    fx.journal(&journal, ROOT_ID, None);
    assert_eq!(expire_after_release(fx.root.path(), later()), EXPIRED_ONE);
    assert!(!journal.exists());
    assert!(kept.iter().all(|journal| journal.exists()));
}

#[test]
fn a_child_with_task_number_zero_is_not_a_child_session() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    let dir = journal.with_extension("");
    fs::create_dir(&dir).unwrap();
    let child = dir.join(format!("t0-{CHILD_ID}.jsonl"));
    fx.journal(&child, CHILD_ID, Some(&journal));
    assert_eq!(run_at(&fx, later()), SKIPPED_ONE);
    assert!(journal.exists() && child.exists());
}

#[test]
fn a_child_whose_id_is_not_a_session_id_is_not_a_child_session() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    let dir = journal.with_extension("");
    fs::create_dir(&dir).unwrap();
    let child = dir.join("t1-notanid.jsonl");
    fx.journal(&child, "notanid", Some(&journal));
    assert_eq!(run_at(&fx, later()), SKIPPED_ONE);
    assert!(journal.exists() && child.exists());
}

#[test]
fn independent_families_in_one_workspace_expire_separately() {
    let fx = Fixture::new();
    let first = fx.active();
    let second = fx.workspace.join(format!("{OTHER_ID}.jsonl"));
    fx.journal(&first, ROOT_ID, None);
    fx.journal(&second, OTHER_ID, None);
    fs::write(second.with_extension("inbox.json"), "[]").unwrap();
    let report = expire_until(fx.root.path(), later(), |report| report.expired == 2);
    assert_eq!(
        report,
        ExpiryReport {
            expired: 2,
            skipped: 0,
            failed: 0
        }
    );
    assert!(!first.exists() && !second.exists());
    assert!(!second.with_extension("inbox.json").exists());
}

#[test]
fn a_name_that_extends_the_session_id_is_not_a_family_member() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    let unrelated = fx.workspace.join(format!("{ROOT_ID}x.inbox.json"));
    fs::write(&unrelated, "leave me").unwrap();
    assert_eq!(expire_after_release(fx.root.path(), later()), EXPIRED_ONE);
    assert!(!journal.exists());
    assert_eq!(fs::read_to_string(&unrelated).unwrap(), "leave me");
}

#[test]
fn a_journal_modified_before_1970_is_old_enough() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fx.touch(
        &journal,
        std::time::UNIX_EPOCH - Duration::from_secs(2_000_000_000),
    );
    assert_eq!(expire_after_release(fx.root.path(), fx.now), EXPIRED_ONE);
    assert!(!journal.exists());
}

#[test]
fn a_workspace_that_cannot_be_opened_is_skipped_once() {
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fs::remove_dir(fx.workspace.join("archive")).unwrap();
    // `archive` exists but is not a directory: opening it fails with an
    // error other than NotFound, so the workspace is not inspected.
    fs::write(fx.workspace.join("archive"), b"").unwrap();
    assert_eq!(run_at(&fx, later()), SKIPPED_ONE);
    assert!(journal.exists());
}

#[test]
fn workspace_identity_changes_when_either_directory_is_replaced() {
    let fx = Fixture::new();
    let root = fsops::open_dir_no_follow(fx.root.path()).unwrap();
    let open = || Workspace::open(&root, WORKSPACE).unwrap();
    let first = open();
    assert!(first.same_identity(&open()).unwrap());

    let archive = fx.workspace.join("archive");
    fs::rename(&archive, fx.root.path().join("old-archive")).unwrap();
    let without_archive = open();
    assert!(!first.same_identity(&without_archive).unwrap());
    assert!(!without_archive.same_identity(&first).unwrap());
    fs::create_dir(&archive).unwrap();
    assert!(!first.same_identity(&open()).unwrap(), "new archive inode");

    let current = open();
    let old = fx.root.path().join("old-workspace");
    fs::rename(&fx.workspace, &old).unwrap();
    fs::create_dir(&fx.workspace).unwrap();
    fs::rename(old.join("archive"), &archive).unwrap();
    assert!(
        !current.same_identity(&open()).unwrap(),
        "new active directory, same archive directory"
    );
}

/// Makes `dir` read-only for the duration of `f`, so unlinking its entries
/// fails with EACCES, and restores its mode before returning.
fn with_read_only<T>(dir: &Path, f: impl FnOnce() -> T) -> T {
    fs::set_permissions(dir, fs::Permissions::from_mode(0o500)).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[allow(unsafe_code)]
fn running_as_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// Runs expiry while the family's child directory is read-only, so removal
/// fails, and returns whether the family's claim survived that failure.
fn claim_after_failed_removal(fx: &Fixture, journal: &Path, now: SystemTime) -> bool {
    let report = with_read_only(&journal.with_extension(""), || {
        expire_until(fx.root.path(), now, |report| report.failed > 0)
    });
    assert_eq!(
        report,
        ExpiryReport {
            expired: 0,
            skipped: 0,
            failed: 1
        }
    );
    assert!(journal.exists(), "the journal is removed last");
    claimed(journal).unwrap()
}

fn release_new_lease(journal: &Path) {
    crate::lease::create_lease_dir(journal, 60).unwrap();
    let (owner, _) = crate::lease::Lease::acquire(journal).unwrap();
    owner.release().unwrap();
}

#[test]
fn an_unmanaged_family_is_removed_without_a_claim() {
    if running_as_root() {
        return;
    }
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fx.child(&journal, &journal);
    assert!(!claim_after_failed_removal(&fx, &journal, later()));
}

#[test]
fn a_family_with_a_lease_publishes_a_claim_before_removal() {
    if running_as_root() {
        return;
    }
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fx.child(&journal, &journal);
    release_new_lease(&journal);
    assert!(claim_after_failed_removal(&fx, &journal, later()));
}

#[test]
fn a_family_whose_child_has_a_lease_publishes_a_claim_before_removal() {
    if running_as_root() {
        return;
    }
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    let child = fx.child(&journal, &journal);
    release_new_lease(&child);
    assert!(claim_after_failed_removal(&fx, &journal, later()));
}
