//! Contract tests for marker validation, marker size limits, error mapping of
//! `read`, `initialize`, `owns_session`, and `session_key`.

use super::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

/// A valid synthetic identity: UUID version nibble `4` at byte 14, variant
/// `8` at byte 19, a 32-character hex session key (the ID without dashes, as
/// `initialize` creates it) and one clean absolute path.
fn base() -> Identity {
    let id = "0123abcd-4567-4def-8abc-0123456789ab".to_owned();
    Identity {
        version: 1,
        session_key: id.replace('-', ""),
        id,
        memory_scope: "project-0123456789ab".to_owned(),
        paths: vec!["/synthetic/project".to_owned()],
    }
}

/// Writes `bytes` as the marker of a new temporary workspace.
fn workspace_with_marker(bytes: &[u8]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".otto")).unwrap();
    fs::write(dir.path().join(MARKER), bytes).unwrap();
    dir
}

fn read_identity(identity: &Identity) -> Result<Option<Identity>, Error> {
    let dir = workspace_with_marker(&serde_json::to_vec(identity).unwrap());
    read(dir.path())
}

fn io_message(errno: i32) -> Error {
    Error::Other(format!(
        "workspace identity: {}",
        std::io::Error::from_raw_os_error(errno)
    ))
}

#[test]
fn opaque_id_length_limit_is_inclusive() {
    assert!(valid_opaque_id(
        &"a".repeat(MAX_SCOPE_ID_BYTES),
        MAX_SCOPE_ID_BYTES
    ));
    assert!(valid_opaque_id("abc", 3));
    assert!(!valid_opaque_id("abcd", 3));
}

#[test]
fn named_workspace_id_keeps_dots_and_underscores_and_maps_the_rest() {
    let hex = "0123456789abcdef";
    assert_eq!(
        named_workspace_id("/synthetic/my.project_1", hex),
        "my.project_1-0123456789ab"
    );
    assert_eq!(named_workspace_id("/synthetic/__", hex), "__-0123456789ab");
    assert_eq!(
        named_workspace_id("/synthetic/a  b!c", hex),
        "a-b-c-0123456789ab"
    );
    assert_eq!(
        named_workspace_id("/synthetic/+++", hex),
        "workspace-0123456789ab"
    );
}

#[test]
fn a_valid_marker_is_read_back_unchanged() {
    assert_eq!(read_identity(&base()), Ok(Some(base())));
    let mut short_key = base();
    short_key.session_key.truncate(16);
    assert_eq!(read_identity(&short_key), Ok(Some(short_key.clone())));
}

#[test]
fn each_validation_rule_alone_rejects_the_marker() {
    let mut cases: Vec<(&str, Identity)> = Vec::new();
    let mut add = |name, change: fn(&mut Identity)| {
        let mut identity = base();
        change(&mut identity);
        cases.push((name, identity));
    };
    add("version 2", |i| i.version = 2);
    add("id of 35 bytes", |i| {
        i.id.pop();
    });
    add("non-hex id byte", |i| i.id.replace_range(0..1, "g"));
    add("version nibble 5", |i| i.id.replace_range(14..15, "5"));
    add("variant nibble c", |i| i.id.replace_range(19..20, "c"));
    add("session key of 31 bytes", |i| {
        i.session_key.pop();
    });
    add("non-hex session key", |i| {
        i.session_key.replace_range(31..32, "g")
    });
    add("memory scope with a space", |i| {
        i.memory_scope = "has space".to_owned()
    });
    add("no paths", |i| i.paths.clear());
    add("relative path", |i| {
        i.paths = vec!["synthetic/project".to_owned()]
    });
    add("control character in path", |i| {
        i.paths = vec!["/synthetic/pro\u{7}ject".to_owned()]
    });
    add("unclean path", |i| {
        i.paths = vec!["/synthetic/project/".to_owned()]
    });
    for (name, identity) in cases {
        assert_eq!(
            read_identity(&identity),
            Err(Error::InvalidIdentity),
            "{name}"
        );
    }
}

/// The valid base identity as JSON, padded with leading spaces to `len` bytes.
/// Leading padding makes a truncated read fail to parse.
fn padded_marker(len: usize) -> Vec<u8> {
    let json = serde_json::to_vec(&base()).unwrap();
    let mut bytes = vec![b' '; len - json.len()];
    bytes.extend_from_slice(&json);
    bytes
}

#[test]
fn a_marker_of_exactly_64_kib_is_read_and_one_byte_more_is_rejected() {
    let limit = 64 * 1024;
    let dir = workspace_with_marker(&padded_marker(limit));
    assert_eq!(read(dir.path()), Ok(Some(base())));
    let dir = workspace_with_marker(&padded_marker(limit + 1));
    assert_eq!(read(dir.path()), Err(Error::InvalidIdentity));
}

#[test]
fn a_directory_in_place_of_the_marker_is_an_invalid_identity() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(MARKER)).unwrap();
    assert_eq!(read(dir.path()), Err(Error::InvalidIdentity));
}

#[test]
fn a_fifo_in_place_of_the_marker_is_rejected_without_blocking() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".otto")).unwrap();
    let marker = dir.path().join(MARKER);
    let status = std::process::Command::new("mkfifo")
        .arg(&marker)
        .status()
        .unwrap();
    assert!(status.success());
    let (sender, receiver) = std::sync::mpsc::channel();
    let workspace = dir.path().to_path_buf();
    std::thread::spawn(move || sender.send(read(&workspace)).unwrap());
    match receiver.recv_timeout(Duration::from_secs(10)) {
        Ok(result) => assert_eq!(result, Err(Error::InvalidIdentity)),
        Err(_) => {
            // Release a reader blocked in open(2) before failing.
            use std::os::unix::fs::OpenOptionsExt;
            let _ = fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&marker);
            panic!("read blocked on a FIFO marker for 10 s");
        }
    }
}

#[test]
fn read_returns_none_only_for_missing_entries() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read(&dir.path().join("missing")), Ok(None));
    assert_eq!(read(dir.path()), Ok(None));

    let file = dir.path().join("file");
    fs::write(&file, "synthetic").unwrap();
    assert_eq!(read(&file), Err(io_message(libc::ENOTDIR)));

    let workspace = dir.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    fs::write(workspace.join(".otto"), "synthetic").unwrap();
    assert_eq!(read(&workspace), Err(io_message(libc::ENOTDIR)));
}

/// An identity whose pretty JSON is exactly `len` bytes long.
fn identity_of_serialized_len(len: usize) -> Identity {
    let mut identity = base();
    identity.paths = vec!["/".to_owned()];
    let short = serde_json::to_vec_pretty(&identity).unwrap().len();
    identity.paths = vec![format!("/{}", "a".repeat(len - short))];
    assert_eq!(serde_json::to_vec_pretty(&identity).unwrap().len(), len);
    identity
}

#[test]
fn publish_accepts_exactly_64_kib_and_rejects_one_byte_more() {
    let limit = 64 * 1024;
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".otto")).unwrap();
    let otto = otto_fs::open_dir_no_follow(&dir.path().join(".otto")).unwrap();

    let too_large = identity_of_serialized_len(limit + 1);
    assert_eq!(
        publish(&otto, &too_large, &otto_fs::PosixPublish),
        Err(Error::InvalidIdentity)
    );
    assert!(!dir.path().join(MARKER).exists());

    let largest = identity_of_serialized_len(limit);
    assert_eq!(publish(&otto, &largest, &otto_fs::PosixPublish), Ok(()));
    assert_eq!(
        fs::read(dir.path().join(MARKER)).unwrap(),
        serde_json::to_vec_pretty(&largest).unwrap()
    );
    assert_eq!(read(dir.path()), Ok(Some(largest)));
}

#[test]
fn initialize_reports_a_marker_directory_that_cannot_be_created() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("read-only");
    fs::create_dir(&workspace).unwrap();
    fs::set_permissions(&workspace, fs::Permissions::from_mode(0o500)).unwrap();
    let result = initialize(&workspace, "");
    fs::set_permissions(&workspace, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(result, Err(io_message(libc::EACCES)));
    assert!(!workspace.join(".otto").exists());
}

#[test]
fn a_recorded_path_through_a_regular_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = fs::canonicalize(dir.path()).unwrap();
    fs::write(workspace.join("file"), "synthetic").unwrap();
    let recorded = workspace.join("file").join("sub");
    assert_eq!(
        owns_session(workspace.to_str().unwrap(), recorded.to_str().unwrap()),
        Err(io_message(libc::ENOTDIR))
    );
}

#[test]
fn session_key_is_the_marker_session_key_and_creates_a_missing_marker() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = fs::canonicalize(dir.path()).unwrap();
    let workspace = workspace.to_str().unwrap();
    let key = session_key(workspace).unwrap();
    let identity = read(Path::new(workspace)).unwrap().unwrap();
    assert_eq!(key, identity.session_key);
    assert_eq!(key, identity.id.replace('-', ""));
    assert_eq!(session_key(workspace), Ok(key));

    let existing_dir = workspace_with_marker(&serde_json::to_vec(&base()).unwrap());
    let existing = fs::canonicalize(existing_dir.path()).unwrap();
    assert_eq!(
        session_key(existing.to_str().unwrap()),
        Ok(base().session_key)
    );
}
