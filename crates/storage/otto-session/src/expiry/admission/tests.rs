use super::*;
use crate::{Prepared, Store, inspect, list};
use std::fs::{self, File, FileTimes};
use std::path::PathBuf;
use std::time::Duration;

const ID: &str = "11111111111111111111111111111111";
const CHILD_ID: &str = "22222222222222222222222222222222";
const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    workspace: String,
    journal: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        let workspace = fs::canonicalize(workspace)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let root = fs::canonicalize(temp.path()).unwrap().join("sessions");
        let directory = root.join(crate::workspace::session_key(&workspace).unwrap());
        fs::create_dir_all(&directory).unwrap();
        let journal = directory.join(format!("{ID}.jsonl"));
        write_header(&journal, &workspace, ID, None);
        Self {
            _temp: temp,
            root,
            workspace,
            journal,
        }
    }
}

fn write_header(path: &Path, workspace: &str, id: &str, parent: Option<&Path>) {
    let mut header = serde_json::json!({
        "type": "session", "version": 3, "id": id,
        "timestamp": "2020-01-01T00:00:00Z", "cwd": workspace,
    });
    if let Some(parent) = parent {
        header["parentSession"] = serde_json::json!(parent);
    }
    fs::write(path, format!("{header}\n")).unwrap();
}

fn touch(path: &Path, time: SystemTime) {
    File::open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(time))
        .unwrap();
}

fn old() -> SystemTime {
    SystemTime::now() - RETENTION - Duration::from_secs(60)
}

#[test]
fn durable_claim_overrides_recent_activity_for_parent_and_child() {
    let fx = Fixture::new();
    let child_dir = fx.journal.with_extension("");
    fs::create_dir(&child_dir).unwrap();
    let child = child_dir.join(format!("t1-{CHILD_ID}.jsonl"));
    write_header(&child, &fx.workspace, CHILD_ID, Some(&fx.journal));
    let claim = fx
        .journal
        .parent()
        .unwrap()
        .join(super::super::claim::name(ID));
    // An interrupted collection still owns the family: do not read through
    // the published name, even with an invalid claim payload.
    fs::write(&claim, b"synthetic interrupted claim").unwrap();
    assert_eq!(
        admit(&fx.journal).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(Store::read_entries(&child).is_err());
    assert!(Prepared::prepare(&fx.journal, Some(60)).is_err());
    assert!(
        list(&fx.root, &fx.workspace, "", 20)
            .unwrap()
            .sessions
            .is_empty()
    );
    assert!(fx.journal.is_file() && child.is_file() && claim.is_file());
}

#[test]
fn exact_boundary_is_inclusive() {
    let fx = Fixture::new();
    let modified = old();
    touch(&fx.journal, modified);
    let on_boundary = fs::metadata(&fx.journal).unwrap().modified().unwrap() + RETENTION;
    let before_boundary = on_boundary - Duration::from_nanos(1);
    assert!(check(&fx.journal, || family_expired(&fx.journal, before_boundary)).is_ok());
    let error = check(&fx.journal, || family_expired(&fx.journal, on_boundary)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn ordinary_and_stale_listed_paths_refuse_resume_and_lease_creation() {
    let fx = Fixture::new();
    assert_eq!(
        list(&fx.root, &fx.workspace, "", 20)
            .unwrap()
            .sessions
            .len(),
        1
    );
    touch(&fx.journal, old());
    let before = fs::read(&fx.journal).unwrap();
    let rows = list(&fx.root, &fx.workspace, "", 20).unwrap();
    assert!(rows.sessions.is_empty());
    assert_eq!(rows.skipped, 1);
    assert!(inspect(&fx.journal).is_err());
    assert!(Store::read_entries(&fx.journal).is_err());
    assert!(Store::open(&fx.journal).is_err());
    assert!(Prepared::prepare(&fx.journal, Some(60)).is_err());
    assert!(Prepared::prepare_listed(&fx.root, &fx.workspace, &fx.journal, Some(60)).is_err());
    assert!(!crate::lease::is_lease_managed(&fx.journal).unwrap());
    assert_eq!(fs::read(&fx.journal).unwrap(), before);
}

#[test]
fn archives_and_direct_child_paths_follow_the_same_family_age() {
    let fx = Fixture::new();
    let archive = fx.journal.parent().unwrap().join("archive");
    fs::create_dir(&archive).unwrap();
    let archived = archive.join(fx.journal.file_name().unwrap());
    fs::rename(&fx.journal, &archived).unwrap();
    let child_dir = archived.with_extension("");
    fs::create_dir(&child_dir).unwrap();
    let child = child_dir.join(format!("t1-{CHILD_ID}.jsonl"));
    // Archive moves the files but does not rewrite the recorded parent path.
    write_header(&child, &fx.workspace, CHILD_ID, Some(&fx.journal));
    touch(&archived, old());
    touch(&child_dir, old());
    assert!(
        inspect(&archived).is_ok(),
        "fresh child keeps its family available"
    );
    Prepared::prepare_listed(&fx.root, &fx.workspace, &archived, None)
        .unwrap()
        .close()
        .unwrap();
    touch(&child, old());
    assert!(Prepared::prepare_listed(&fx.root, &fx.workspace, &archived, None).is_err());
    assert!(Store::open(&child).is_err());
    assert!(Store::read_entries(&child).is_err());
}

#[test]
fn a_fresh_replacement_does_not_admit_an_unlinked_read_descriptor() {
    let fx = Fixture::new();
    touch(&fx.journal, old());
    let stale = File::open(&fx.journal).unwrap();
    fs::remove_file(&fx.journal).unwrap();
    write_header(&fx.journal, &fx.workspace, ID, None);
    assert!(admit(&fx.journal).is_ok());
    assert!(admit_read(&fx.journal, &stale.metadata().unwrap()).is_err());
}

#[test]
fn own_post_lock_recheck_does_not_turn_idle_history_into_a_live_family() {
    let fx = Fixture::new();
    let lock = File::open(&fx.journal).unwrap();
    otto_platform::fsops::files::JournalFile::lock_exclusive(&lock).unwrap();
    touch(&fx.journal, old());
    assert!(
        admit(&fx.journal).is_ok(),
        "read permits an old busy journal"
    );
    let error = admit_locked(&fx.journal, &lock.metadata().unwrap()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn contended_old_child_does_not_authorize_resume_of_the_root() {
    let fx = Fixture::new();
    let child_dir = fx.journal.with_extension("");
    fs::create_dir(&child_dir).unwrap();
    let child = child_dir.join(format!("t1-{CHILD_ID}.jsonl"));
    write_header(&child, &fx.workspace, CHILD_ID, Some(&fx.journal));
    for path in [&fx.journal, &child, &child_dir] {
        touch(path, old());
    }
    let lock = File::open(&child).unwrap();
    otto_platform::fsops::files::JournalFile::lock_exclusive(&lock).unwrap();
    let root_before = fs::read(&fx.journal).unwrap();
    assert_eq!(
        Prepared::prepare(&fx.journal, None).unwrap_err().kind(),
        PiErrorKind::Busy
    );
    assert_eq!(
        Prepared::prepare_listed(&fx.root, &fx.workspace, &fx.journal, Some(60))
            .unwrap_err()
            .kind(),
        PiErrorKind::Busy
    );
    assert_eq!(fs::read(&fx.journal).unwrap(), root_before);
    assert!(child.is_file());
    assert!(!crate::lease::is_lease_managed(&fx.journal).unwrap());
}

#[test]
fn live_writer_keeps_an_old_family_available_for_reads_without_refreshing_it() {
    let fx = Fixture::new();
    let writer = Prepared::prepare(&fx.journal, None).unwrap();
    touch(&fx.journal, old());
    let modified = fs::metadata(&fx.journal).unwrap().modified().unwrap();
    let rows = list(&fx.root, &fx.workspace, &fx.journal.to_string_lossy(), 20).unwrap();
    assert!(rows.sessions[0].current);
    assert!(inspect(&fx.journal).is_ok());
    assert!(Store::read_entries(&fx.journal).is_ok());
    assert_eq!(
        fs::metadata(&fx.journal).unwrap().modified().unwrap(),
        modified
    );
    writer.close().unwrap();
    assert!(inspect(&fx.journal).is_err());
}
