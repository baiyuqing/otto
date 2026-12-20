//! Retention cleanup of inactive diagnostic families: which lock names form a
//! family, the seven-day age limit applied at startup, a family whose member
//! cannot be removed, and FIFOs planted under family names.
use super::*;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};

/// A 32-digit hexadecimal id, the shape of `otto_random::random_id`.
const ID: &str = "0123456789abcdef0123456789abcdef";
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const HOUR: Duration = Duration::from_secs(60 * 60);

#[allow(unsafe_code)]
fn mkfifo(path: &Path) {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `path` is a NUL-terminated string that outlives the call.
    let result = unsafe { libc::mkfifo(path.as_ptr(), 0o600) };
    assert_eq!(result, 0, "{}", io::Error::last_os_error());
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Runs `cleanup` on `logs` (every family counts as expired) in a thread and
/// reports whether it returned within 5 s. If it did not, it is blocked in
/// `open(2)` on `fifo`, waiting for a writer; a non-blocking writer open then
/// releases it so that the thread ends.
fn cleanup_finishes(logs: &Path, fifo: &Path) -> bool {
    let dir = otto_fs::open_dir_no_follow(logs).unwrap();
    let (done, finished) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        cleanup(
            &dir,
            SystemTime::now() + Duration::from_secs(60),
            Duration::ZERO,
        );
        let _ = done.send(());
    });
    if finished.recv_timeout(Duration::from_secs(5)).is_ok() {
        worker.join().unwrap();
        return true;
    }
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(fifo);
    let _ = finished.recv_timeout(Duration::from_secs(5));
    false
}

/// A family lock is `diagnostic-<pid>-<32 hex digits>.lock`; the family prefix
/// is the name without `.lock`. Each rejected name breaks exactly one part of
/// that rule.
#[test]
fn family_accepts_only_diagnostic_pid_and_32_hex_digit_lock_names() {
    let valid = format!("diagnostic-123-{ID}");
    assert_eq!(family(&format!("{valid}.lock")), Some(valid.as_str()));
    let short = &ID[1..];
    for name in [
        format!("{valid}.jsonl"),
        format!("diagnostic-123-{ID}-7.lock"),
        format!("other-123-{ID}.lock"),
        format!("diagnostic--{ID}.lock"),
        format!("diagnostic-12a-{ID}.lock"),
        format!("diagnostic-123-{short}.lock"),
        format!("diagnostic-123-{short}g.lock"),
    ] {
        assert_eq!(family(&name), None, "{name}");
    }
}

/// `docs/manual/observability.md`: "On startup, Otto removes inactive families
/// whose latest file activity is over seven days old". One hour on either side
/// of seven days decides the outcome.
#[test]
fn startup_removes_only_families_inactive_for_seven_days() {
    let home = tempfile::tempdir().unwrap();
    let logs = home.path().join(".otto/logs");
    std::fs::create_dir_all(&logs).unwrap();
    let recent = format!("diagnostic-11-{ID}");
    let stale = format!("diagnostic-12-{ID}");
    let suffixes = [".lock", ".jsonl", ".jsonl.1"];
    for (prefix, age) in [(&recent, DAY * 7 - HOUR), (&stale, DAY * 7 + HOUR)] {
        for suffix in suffixes {
            let file = File::create(logs.join(format!("{prefix}{suffix}"))).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
        }
    }

    let writer = Writer::open(home.path(), "test").unwrap();
    for suffix in suffixes {
        assert!(
            exists(&logs.join(format!("{recent}{suffix}"))),
            "{recent}{suffix}"
        );
        assert!(
            !exists(&logs.join(format!("{stale}{suffix}"))),
            "{stale}{suffix}"
        );
    }
    assert!(exists(&logs.join(format!("{}.jsonl", writer.prefix))));
}

/// Cleanup removes the lock only after every member is gone, so a family with a
/// member that `unlink` refuses (here a directory) keeps its lock. Missing
/// members (`.jsonl.1` to `.jsonl.3` of the second family) do not count as
/// failures.
#[test]
fn a_family_whose_member_cannot_be_removed_keeps_its_lock() {
    let home = tempfile::tempdir().unwrap();
    let logs = home.path().join("logs");
    std::fs::create_dir(&logs).unwrap();
    let blocked = format!("diagnostic-13-{ID}");
    let plain = format!("diagnostic-14-{ID}");
    for prefix in [&blocked, &plain] {
        std::fs::write(logs.join(format!("{prefix}.lock")), "").unwrap();
        std::fs::write(logs.join(format!("{prefix}.jsonl")), "{}\n").unwrap();
    }
    std::fs::create_dir(logs.join(format!("{blocked}.jsonl.2"))).unwrap();

    let dir = otto_fs::open_dir_no_follow(&logs).unwrap();
    cleanup(
        &dir,
        SystemTime::now() + Duration::from_secs(60),
        Duration::ZERO,
    );

    assert!(!exists(&logs.join(format!("{blocked}.jsonl"))));
    assert!(logs.join(format!("{blocked}.jsonl.2")).is_dir());
    assert!(exists(&logs.join(format!("{blocked}.lock"))));
    assert!(!exists(&logs.join(format!("{plain}.jsonl"))));
    assert!(!exists(&logs.join(format!("{plain}.lock"))));
}

/// The owner probe opens the lock name non-blocking, so a FIFO there returns
/// at once; it is not a regular file and is left alone.
#[test]
fn a_fifo_under_a_lock_name_does_not_block_cleanup() {
    let home = tempfile::tempdir().unwrap();
    let logs = home.path().join("logs");
    std::fs::create_dir(&logs).unwrap();
    let fifo = logs.join(format!("diagnostic-15-{ID}.lock"));
    mkfifo(&fifo);

    assert!(
        cleanup_finishes(&logs, &fifo),
        "cleanup blocked on the lock FIFO"
    );
    assert!(
        std::fs::symlink_metadata(&fifo)
            .unwrap()
            .file_type()
            .is_fifo()
    );
}

/// The member scan opens each segment name non-blocking, so a FIFO there
/// returns at once and is removed with its expired family.
#[test]
fn a_fifo_under_a_segment_name_does_not_block_cleanup() {
    let home = tempfile::tempdir().unwrap();
    let logs = home.path().join("logs");
    std::fs::create_dir(&logs).unwrap();
    let prefix = format!("diagnostic-16-{ID}");
    let lock = logs.join(format!("{prefix}.lock"));
    std::fs::write(&lock, "").unwrap();
    let fifo = logs.join(format!("{prefix}.jsonl"));
    mkfifo(&fifo);

    assert!(
        cleanup_finishes(&logs, &fifo),
        "cleanup blocked on the segment FIFO"
    );
    assert!(!exists(&fifo));
    assert!(!exists(&lock));
}
