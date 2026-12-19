//! The errors `Prepared::prepare` and `Prepared::prepare_listed` return when
//! the session directory or file is missing, is a symlink, or is not a
//! regular file.

use super::*;
use otto_transcript::PiError;

/// A closed session. Returns its path, the root and the workspace string.
fn closed_session(temp: &TempDir) -> (PathBuf, PathBuf, String) {
    let (store, root) = new_store(temp);
    store.append_message(&user("hello")).expect("append");
    let path = PathBuf::from(store.path());
    let workspace = store.header().workspace;
    store.close().expect("close");
    (path, root, workspace)
}

fn prepare_error(path: &Path) -> PiError {
    Prepared::prepare(path, None)
        .map(|_| ())
        .expect_err("prepare fails")
}

fn listed_error(root: &Path, workspace: &str, path: &Path) -> PiError {
    Prepared::prepare_listed(root, workspace, path, None)
        .map(|_| ())
        .expect_err("prepare_listed fails")
}

#[test]
fn a_missing_listed_session_directory_is_reported_as_gone() {
    let temp = TempDir::new();
    let (path, root, workspace) = closed_session(&temp);
    let directory = path.parent().expect("session directory").to_path_buf();
    fs::rename(&directory, temp.join("moved")).expect("move the directory away");
    let error = listed_error(&root, &workspace, &path);
    assert_eq!(
        error.to_string(),
        PiError::invalid("listed session directory no longer exists").to_string()
    );
}

#[test]
fn a_listed_session_directory_that_is_a_symlink_is_not_opened() {
    let temp = TempDir::new();
    let (path, root, workspace) = closed_session(&temp);
    let directory = path.parent().expect("session directory").to_path_buf();
    let moved = temp.join("moved");
    fs::rename(&directory, &moved).expect("move the directory away");
    std::os::unix::fs::symlink(&moved, &directory).expect("symlink in its place");
    let error = listed_error(&root, &workspace, &path).to_string();
    // `openat` with `O_NOFOLLOW | O_DIRECTORY` on a symlink fails with
    // `ELOOP` on Linux and `ENOTDIR` on macOS.
    let symlink = PiError::invalid("session directory is a symlink").to_string();
    let not_directory = PiError::invalid("session directory is not a directory").to_string();
    assert!(error == symlink || error == not_directory, "{error}");
}

#[test]
fn a_missing_session_file_reports_the_open_error() {
    let temp = TempDir::new();
    let (path, _, _) = closed_session(&temp);
    fs::remove_file(&path).expect("remove the session file");
    let error = prepare_error(&path);
    assert_eq!(error.kind(), PiErrorKind::Other, "{error}");
    assert!(error.to_string().contains("open session file: "), "{error}");
}

#[test]
fn a_session_path_that_is_a_fifo_is_not_a_regular_file() {
    let temp = TempDir::new();
    let (path, root, workspace) = closed_session(&temp);
    fs::remove_file(&path).expect("remove the session file");
    let name = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).expect("path");
    // SAFETY: `name` is a NUL-terminated path that outlives the call.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0, "mkfifo");

    let error = prepare_error(&path);
    assert_eq!(
        error.to_string(),
        PiError::invalid("session file is not a regular file").to_string()
    );
    let error = listed_error(&root, &workspace, &path);
    assert_eq!(
        error.to_string(),
        PiError::invalid("listed session file is not a regular file").to_string()
    );
}
