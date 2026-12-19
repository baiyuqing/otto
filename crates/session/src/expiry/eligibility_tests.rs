//! Path resolution for the writer gate and the claim check, the writer
//! admission of an expired family, and the error a reader gets for it.

use super::tests::*;
use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;

#[test]
fn the_writer_gate_resolves_a_path_whose_directory_does_not_exist_yet() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("missing").join("x.jsonl");
    assert!(
        writer_gate(&path).unwrap().is_none(),
        "not a session layout"
    );
}

#[test]
fn the_writer_gate_reports_a_directory_that_cannot_be_resolved() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("file");
    fs::write(&file, b"").unwrap();
    let error = writer_gate(&file.join("sub").join("x.jsonl")).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));
}

#[allow(unsafe_code)]
fn running_as_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

#[test]
fn a_claim_that_cannot_be_examined_is_an_error_not_an_absent_claim() {
    if running_as_root() {
        return;
    }
    let fx = Fixture::new();
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    // Read but no search permission: the directory opens, but looking up
    // the claim name in it fails with EACCES.
    fs::set_permissions(&fx.workspace, fs::Permissions::from_mode(0o400)).unwrap();
    let result = claimed(&journal);
    fs::set_permissions(&fx.workspace, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EACCES));
    assert!(!claimed(&journal).unwrap());
}

/// An idle family by the real clock: its only file was last modified one
/// minute before the retention window began.
fn expired_family(fx: &Fixture) -> PathBuf {
    let journal = fx.active();
    fx.journal(&journal, ROOT_ID, None);
    fx.touch(
        &journal,
        SystemTime::now() - RETENTION - Duration::from_secs(60),
    );
    journal
}

#[test]
fn a_writer_is_not_admitted_to_an_expired_family() {
    let fx = Fixture::new();
    let journal = expired_family(&fx);
    let error = crate::lease::create_lease_dir(&journal, 60).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(error.to_string(), "session family expired");
    assert!(!journal.with_extension("lease").exists());
}

#[test]
fn opening_an_expired_family_is_an_invalid_session_error() {
    let fx = Fixture::new();
    let journal = expired_family(&fx);
    let error = crate::prepared::Prepared::prepare(&journal, None).unwrap_err();
    assert_eq!(error.kind(), otto_transcript::PiErrorKind::Invalid);
    assert_eq!(error.to_string(), "invalid session: session family expired");
}
