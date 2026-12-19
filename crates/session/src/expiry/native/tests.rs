use super::*;

#[test]
fn names_that_are_not_one_path_component_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("a")).unwrap();
    let dir = crate::fsops::open_dir_no_follow(tmp.path()).unwrap();
    for name in ["", ".", "..", "a/b"] {
        let error = stamp_at(&dir, name).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name:?}");
        assert_eq!(error.to_string(), "expected one path component");
        let error = remove_empty_directory(&dir, name).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name:?}");
    }
    assert!(tmp.path().join("a").is_dir());
}

#[test]
fn remove_empty_directory_refuses_a_directory_with_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let full = tmp.path().join("full");
    std::fs::create_dir(&full).unwrap();
    std::fs::write(full.join("entry"), b"kept").unwrap();
    std::fs::create_dir(tmp.path().join("empty")).unwrap();
    let dir = crate::fsops::open_dir_no_follow(tmp.path()).unwrap();

    let error = remove_empty_directory(&dir, "full").unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ENOTEMPTY));
    assert_eq!(std::fs::read(full.join("entry")).unwrap(), b"kept");

    remove_empty_directory(&dir, "empty").unwrap();
    assert!(!tmp.path().join("empty").exists());
}

#[test]
fn stamp_fd_reports_a_failed_fstat() {
    let error = stamp_fd(-1).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EBADF));
}

#[test]
fn stamp_matches_metadata_compares_device_and_inode() {
    let tmp = tempfile::tempdir().unwrap();
    let first = tmp.path().join("first");
    let second = tmp.path().join("second");
    std::fs::write(&first, b"1").unwrap();
    std::fs::write(&second, b"2").unwrap();
    let stamp = stamp_file(&File::open(&first).unwrap()).unwrap();
    assert!(stamp.matches_metadata(&std::fs::metadata(&first).unwrap()));
    // Same device, different inode.
    assert!(!stamp.matches_metadata(&std::fs::metadata(&second).unwrap()));
}
