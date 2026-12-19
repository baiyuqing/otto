//! `list::list` errors for each kind of unusable session directory, the
//! current-row mark for a current path that does not exist, the listed
//! thinking level, and the metadata comparison that detects a candidate
//! changed between two opens.

use super::*;
use otto_transcript::PiError;
use std::os::unix::fs::PermissionsExt;

fn session_dir(root: &Path, workspace: &Path) -> PathBuf {
    root.join(otto_workspace::workspace_key(workspace).expect("key"))
}

fn list_error(root: &Path, workspace: &Path) -> PiError {
    list::list(root, &workspace.to_string_lossy(), "", 10).expect_err("must fail")
}

#[test]
fn list_names_a_symlinked_session_directory() {
    let temp = TempDir::new();
    let (root, workspace, _) = seeded_workspace(&temp, 1);
    let directory = session_dir(&root, &workspace);
    let moved = directory.with_extension("moved");
    fs::rename(&directory, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &directory).unwrap();
    let error = list_error(&root, &workspace);
    assert_eq!(error.kind(), PiErrorKind::Invalid);
    // `openat` with `O_DIRECTORY | O_NOFOLLOW` on a symlink fails with ELOOP
    // on Linux and with ENOTDIR on macOS.
    let expected = if cfg!(target_os = "linux") {
        "invalid session: session directory is a symlink"
    } else {
        "invalid session: session directory is not a directory"
    };
    assert_eq!(error.to_string(), expected);
}

#[test]
fn list_names_a_session_directory_that_is_a_regular_file() {
    let temp = TempDir::new();
    let (root, workspace, _) = seeded_workspace(&temp, 1);
    let directory = session_dir(&root, &workspace);
    fs::rename(&directory, directory.with_extension("moved")).unwrap();
    fs::write(&directory, b"not a directory").unwrap();
    let error = list_error(&root, &workspace);
    assert_eq!(error.kind(), PiErrorKind::Invalid);
    assert_eq!(
        error.to_string(),
        "invalid session: session directory is not a directory"
    );
}

#[test]
fn list_reports_any_other_open_failure_of_the_session_directory_as_is() {
    let temp = TempDir::new();
    let (root, workspace, _) = seeded_workspace(&temp, 1);
    let directory = session_dir(&root, &workspace);
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o000)).unwrap();
    let result = list::list(&root, &workspace.to_string_lossy(), "", 10);
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let error = result.expect_err("an unreadable session directory fails the listing");
    assert_ne!(error.kind(), PiErrorKind::Invalid);
    assert!(
        error.to_string().starts_with("open session directory: "),
        "{error}"
    );
}

#[test]
fn a_current_path_that_does_not_exist_marks_no_row() {
    let temp = TempDir::new();
    let (root, workspace, _) = seeded_workspace(&temp, 2);
    let missing = temp.join("missing.jsonl");
    let result = list::list(
        &root,
        &workspace.to_string_lossy(),
        &missing.to_string_lossy(),
        10,
    )
    .unwrap();
    assert_eq!(result.sessions.len(), 2);
    assert_eq!(result.skipped, 0);
    assert!(result.sessions.iter().all(|info| !info.current));
}

#[test]
fn list_reports_the_recorded_thinking_level() {
    let temp = TempDir::new();
    let (store, root) = new_store(&temp);
    store.append_message(&user("thinking")).unwrap();
    let workspace = store.header().workspace;
    let listed = list::list(&root, &workspace, "", 10).unwrap();
    assert_eq!(listed.sessions.len(), 1);
    assert_eq!(listed.sessions[0].thinking, "");

    for level in ["low", "medium", "high", "xhigh", "max"] {
        store.update_thinking_level(level).unwrap();
        let listed = list::list(&root, &workspace, "", 10).unwrap();
        assert_eq!(listed.skipped, 0, "{level}");
        assert_eq!(listed.sessions.len(), 1, "{level}");
        assert_eq!(listed.sessions[0].thinking, level);
    }
}

fn metadata(path: &Path) -> fs::Metadata {
    fs::symlink_metadata(path).unwrap()
}

#[test]
fn candidate_metadata_matches_only_the_same_unchanged_file() {
    use list::same_list_candidate_metadata as same;
    let temp = TempDir::new();
    let first = temp.join("first.jsonl");
    let second = temp.join("second.jsonl");
    for path in [&first, &second] {
        fs::write(path, b"0123456789").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        set_modified(path, 5_000);
    }
    let before = metadata(&first);
    assert!(same(&before, &metadata(&first)));

    // Different files with equal mode, length and mtime.
    assert!(!same(&before, &metadata(&second)));

    // The same file with another mode.
    fs::set_permissions(&first, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!same(&before, &metadata(&first)));
    fs::set_permissions(&first, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(same(&before, &metadata(&first)));

    // The same file with another length but the original mtime.
    fs::write(&first, b"0123456789abc").unwrap();
    set_modified(&first, 5_000);
    assert!(!same(&before, &metadata(&first)));

    // The same file with the original length but another mtime.
    fs::write(&first, b"9876543210").unwrap();
    set_modified(&first, 6_000);
    assert!(!same(&before, &metadata(&first)));
    set_modified(&first, 5_000);
    assert!(same(&before, &metadata(&first)));
}
