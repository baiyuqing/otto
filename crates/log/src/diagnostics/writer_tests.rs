//! The segment files of one writer: the 5 MiB rotation size and its
//! boundaries, the open flags of the segment and owner descriptors, exclusive
//! creation, appending after a reopen, and the error `Writer::open` returns
//! when it cannot create the log directories.
use super::*;
use std::os::fd::AsRawFd;
use std::path::PathBuf;

/// The rotation size stated in `docs/manual/observability.md` ("Files rotate
/// at 5 MiB"). Written out here so that a change to `SEGMENT_BYTES` fails.
const DOCUMENTED_SEGMENT_BYTES: usize = 5 * 1024 * 1024;

fn segment(home: &Path, writer: &Writer, suffix: &str) -> PathBuf {
    home.join(".otto/logs")
        .join(format!("{}{suffix}", writer.prefix))
}

fn len(path: &Path) -> Option<u64> {
    std::fs::symlink_metadata(path).ok().map(|m| m.len())
}

/// The status flags of an open descriptor (`fcntl(F_GETFL)`).
#[allow(unsafe_code)]
fn status_flags(file: &File) -> libc::c_int {
    // SAFETY: the borrowed descriptor stays open through the call, and
    // F_GETFL only reads the descriptor's flags.
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    assert!(flags >= 0, "{}", io::Error::last_os_error());
    flags
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// True when this process can create entries in a directory without write
/// permission (for example as root), which makes the permission tests moot.
fn ignores_permissions(dir: &Path) -> bool {
    let probe = dir.join("probe");
    let created = std::fs::create_dir(&probe).is_ok();
    if created {
        std::fs::remove_dir(&probe).unwrap();
    }
    created
}

#[test]
fn a_segment_rotates_only_when_the_next_record_would_exceed_5_mib() {
    let home = tempfile::tempdir().unwrap();
    let mut writer = Writer::open(home.path(), "test").unwrap();
    writer.append(b"a").unwrap();
    writer
        .append(&vec![b'b'; DOCUMENTED_SEGMENT_BYTES - 1])
        .unwrap();
    let full = Some(DOCUMENTED_SEGMENT_BYTES as u64);
    assert_eq!(len(&segment(home.path(), &writer, ".jsonl")), full);
    assert_eq!(len(&segment(home.path(), &writer, ".jsonl.1")), None);

    writer.append(b"c").unwrap();
    assert_eq!(len(&segment(home.path(), &writer, ".jsonl.1")), full);
    assert_eq!(
        std::fs::read(segment(home.path(), &writer, ".jsonl")).unwrap(),
        b"c"
    );
}

/// A record that brings the segment to exactly the limit stays in it; the
/// next byte rotates.
#[test]
fn a_record_that_exactly_fills_the_limit_stays_in_the_segment() {
    let home = tempfile::tempdir().unwrap();
    let mut writer = Writer::open(home.path(), "test").unwrap();
    writer.limit = 100;
    writer.append(&[b'a'; 60]).unwrap();
    writer.append(&[b'b'; 40]).unwrap();
    assert_eq!(len(&segment(home.path(), &writer, ".jsonl")), Some(100));
    assert_eq!(len(&segment(home.path(), &writer, ".jsonl.1")), None);

    writer.append(b"c").unwrap();
    assert_eq!(len(&segment(home.path(), &writer, ".jsonl.1")), Some(100));
    assert_eq!(len(&segment(home.path(), &writer, ".jsonl")), Some(1));
}

/// A record larger than the limit is written to an empty segment as it is;
/// rotating would only produce an empty backup and drop the oldest one.
#[test]
fn an_oversized_record_goes_into_an_empty_segment_without_rotation() {
    let home = tempfile::tempdir().unwrap();
    let mut writer = Writer::open(home.path(), "test").unwrap();
    writer.limit = 100;
    writer.append(&[b'a'; 150]).unwrap();
    assert_eq!(len(&segment(home.path(), &writer, ".jsonl")), Some(150));
    assert_eq!(len(&segment(home.path(), &writer, ".jsonl.1")), None);
    assert_eq!(writer.size, 150);
}

/// After a failed rotation the writer reopens the segment by name. The
/// reopened descriptor appends after the bytes already in the file.
#[test]
fn a_reopened_segment_appends_after_the_existing_records() {
    let home = tempfile::tempdir().unwrap();
    let mut writer = Writer::open(home.path(), "test").unwrap();
    writer.append(b"first\n").unwrap();
    writer.reopen = true;
    writer.append(b"second\n").unwrap();
    assert!(!writer.reopen);
    assert_eq!(writer.size, 13);
    assert_eq!(
        std::fs::read_to_string(segment(home.path(), &writer, ".jsonl")).unwrap(),
        "first\nsecond\n"
    );
}

#[test]
fn an_exclusive_segment_create_refuses_an_existing_name() {
    let home = tempfile::tempdir().unwrap();
    let writer = Writer::open(home.path(), "test").unwrap();
    create(&writer.dir, "claimed.jsonl", true).unwrap();
    let error = create(&writer.dir, "claimed.jsonl", true).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    let reopened = create(&writer.dir, "claimed.jsonl", false).unwrap();
    assert_eq!(
        reopened.metadata().unwrap().permissions().mode() & 0o777,
        0o600
    );
}

/// The segment is write-only, append and non-blocking; the owner lock file is
/// read-write and non-blocking, and its lock is held. The owner name holds a
/// random id, so a test cannot plant a file or FIFO under it in advance; the
/// descriptor flags are the observable result of the open.
#[test]
fn the_segment_and_owner_descriptors_carry_their_open_flags() {
    let home = tempfile::tempdir().unwrap();
    let writer = Writer::open(home.path(), "test").unwrap();
    let file = status_flags(&writer.file);
    assert_eq!(file & libc::O_ACCMODE, libc::O_WRONLY);
    assert_ne!(file & libc::O_APPEND, 0);
    assert_ne!(file & libc::O_NONBLOCK, 0);

    let owner = status_flags(&writer._owner);
    assert_eq!(owner & libc::O_ACCMODE, libc::O_RDWR);
    assert_ne!(owner & libc::O_NONBLOCK, 0);
    let lock = segment(home.path(), &writer, ".lock");
    assert_eq!(
        std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let competitor = File::open(&lock).unwrap();
    assert_eq!(
        otto_fs::try_lock_exclusive(&competitor).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

/// A home where `.otto` cannot be created fails with the `mkdir` error, not
/// with the `NotFound` of the following open.
#[test]
fn a_home_without_write_permission_reports_the_mkdir_error() {
    let home = tempfile::tempdir().unwrap();
    set_mode(home.path(), 0o500);
    if ignores_permissions(home.path()) {
        set_mode(home.path(), 0o700);
        return;
    }
    let result = Writer::open(home.path(), "test");
    set_mode(home.path(), 0o700);
    let Err(error) = result else {
        panic!("Writer::open succeeded in a read-only home");
    };
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    assert!(!home.path().join(".otto").exists());
}

/// The same for `.otto/logs` inside an existing `.otto` without write
/// permission.
#[test]
fn an_otto_directory_without_write_permission_reports_the_mkdir_error() {
    let home = tempfile::tempdir().unwrap();
    let otto = home.path().join(".otto");
    std::fs::create_dir(&otto).unwrap();
    set_mode(&otto, 0o500);
    if ignores_permissions(&otto) {
        set_mode(&otto, 0o700);
        return;
    }
    let result = Writer::open(home.path(), "test");
    set_mode(&otto, 0o700);
    let Err(error) = result else {
        panic!("Writer::open succeeded in a read-only .otto");
    };
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{error}");
    assert!(!otto.join("logs").exists());
}
