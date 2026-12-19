//! Tests for the heartbeat record: its fixed 512-byte slot, `pwrite_all`,
//! and how acquisition treats a heartbeat that cannot be read.

use super::same_host_tests::{MACHINE, host};
use super::tests::{FakeClock, no_op_keeper};
use super::*;
use std::os::unix::process::ExitStatusExt;

/// A record whose JSON encoding is exactly `len` bytes long.
fn record_with_json_len(len: usize) -> HeartbeatRecord {
    let mut record = HeartbeatRecord {
        epoch: 1,
        pid: 4242,
        seq: 1,
        ..Default::default()
    };
    let base = serde_json::to_string(&record).unwrap().len();
    record.host = "h".repeat(len - base);
    assert_eq!(serde_json::to_string(&record).unwrap().len(), len);
    record
}

fn lease_dir_in(tmp: &Path) -> (PathBuf, fsops::Dir) {
    let session_path = tmp.join("s.jsonl");
    create_lease_dir(&session_path, 6).unwrap();
    let dir = fsops::open_dir_no_follow(&lease_dir(&session_path)).unwrap();
    (session_path, dir)
}

#[test]
fn a_record_of_511_json_bytes_fills_the_slot_before_the_newline() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, dir) = lease_dir_in(tmp.path());
    let record = record_with_json_len(HEARTBEAT_SIZE - 1);

    write_heartbeat_record(&dir, &record).unwrap();

    let bytes = read_heartbeat_bytes(&dir).unwrap();
    let json = serde_json::to_string(&record).unwrap();
    assert_eq!(bytes, [json.as_bytes(), b"\n"].concat());
    assert_eq!(parse_heartbeat(&bytes).unwrap().host, record.host);
}

#[test]
fn a_record_of_512_json_bytes_is_rejected_and_the_slot_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, dir) = lease_dir_in(tmp.path());
    let small = record_with_json_len(100);
    write_heartbeat_record(&dir, &small).unwrap();
    let before = read_heartbeat_bytes(&dir).unwrap();

    let error = write_heartbeat_record(&dir, &record_with_json_len(HEARTBEAT_SIZE)).unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(
        error.to_string(),
        "heartbeat record too large for its fixed-size slot"
    );
    assert_eq!(read_heartbeat_bytes(&dir).unwrap(), before);
}

/// `pwrite_all` returns an error other than `EINTR` instead of retrying it.
/// The call runs on its own thread so that a retry loop fails this test by
/// timeout instead of hanging the test binary.
#[test]
fn pwrite_all_returns_a_write_error() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("read-only");
    std::fs::write(&path, b"").unwrap();
    let file = std::fs::File::open(&path).unwrap();

    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(pwrite_all(&file, b"abc", 0).map_err(|e| e.raw_os_error()));
    });
    let result = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("pwrite_all returned");
    assert_eq!(result, Err(Some(libc::EBADF)));
}

const PARTIAL_WRITE_TEST_CHILD: &str = "OTTO_SESSION_PARTIAL_WRITE_TEST_CHILD";

/// With `RLIMIT_FSIZE` at 100 bytes, `pwrite` of 512 bytes at offset 0
/// writes 100 bytes, and the next `pwrite`, at offset 100, fails with
/// `EFBIG`. `pwrite_all` continues at the offset after the bytes written and
/// returns that error. The limit applies to the whole process, so the
/// scenario runs in a re-executed test binary.
#[test]
fn pwrite_all_continues_a_partial_write_at_the_next_offset() {
    if std::env::var_os(PARTIAL_WRITE_TEST_CHILD).is_some() {
        partial_write_scenario();
        return;
    }
    let name = otto_faults::crash::name_of(&|| {});
    let child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", &name, "--nocapture", "--test-threads=1"])
        .env(PARTIAL_WRITE_TEST_CHILD, "1")
        .output()
        .expect("run the partial-write scenario process");
    assert!(
        child.status.success(),
        "partial-write scenario failed ({:?}, signal {:?}): {}",
        child.status.code(),
        child.status.signal(),
        String::from_utf8_lossy(&child.stderr)
    );
    assert!(
        String::from_utf8_lossy(&child.stdout).contains("1 passed; 0 failed;"),
        "child did not execute the partial-write scenario: {}",
        String::from_utf8_lossy(&child.stdout)
    );
}

fn partial_write_scenario() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("partial");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .unwrap();
    let buf: Vec<u8> = (0..512u32).map(|i| (i % 251) as u8).collect();

    let mut previous = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `previous` is a valid rlimit to fill and to pass back; the
    // signal disposition change only affects this re-executed process.
    let result = unsafe {
        assert_eq!(libc::getrlimit(libc::RLIMIT_FSIZE, &mut previous), 0);
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        let limited = libc::rlimit {
            rlim_cur: 100,
            rlim_max: previous.rlim_max,
        };
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limited), 0);
        let result = pwrite_all(&file, &buf, 0);
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &previous), 0);
        result
    };

    assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EFBIG));
    assert_eq!(std::fs::read(&path).unwrap(), &buf[..100]);
}

/// A lease directory with an epoch-1 marker whose `heartbeat` is a symlink
/// to a valid heartbeat file. Opening it with `O_NOFOLLOW` fails with
/// `ELOOP`, an error other than a missing file.
fn session_with_symlinked_heartbeat(tmp: &Path) -> PathBuf {
    let (session_path, dir) = lease_dir_in(tmp);
    create_epoch_marker(&dir, 1).unwrap();
    let dir_path = lease_dir(&session_path);
    write_heartbeat_record(&dir, &record_with_json_len(100)).unwrap();
    std::fs::rename(dir_path.join("heartbeat"), tmp.join("target")).unwrap();
    std::os::unix::fs::symlink(tmp.join("target"), dir_path.join("heartbeat")).unwrap();
    session_path
}

#[test]
fn pending_wait_reports_a_heartbeat_that_cannot_be_opened() {
    let tmp = tempfile::tempdir().unwrap();
    let session_path = session_with_symlinked_heartbeat(tmp.path());

    let error = pending_wait_with_host(&session_path, &host(MACHINE)).unwrap_err();

    assert_eq!(error.raw_os_error(), Some(libc::ELOOP));
}

#[test]
fn acquire_fails_when_the_heartbeat_cannot_be_read_during_the_wait() {
    let tmp = tempfile::tempdir().unwrap();
    let (session_path, dir) = lease_dir_in(tmp.path());
    create_epoch_marker(&dir, 1).unwrap();
    write_heartbeat_record(&dir, &record_with_json_len(100)).unwrap();
    let dir_path = lease_dir(&session_path);
    let moved = dir_path.clone();
    let target = tmp.path().join("target");
    // At the first poll the heartbeat becomes a symlink, which the poll
    // cannot open.
    let clock = FakeClock::with_on_sleep(move || {
        if !target.exists() {
            std::fs::rename(moved.join("heartbeat"), &target).unwrap();
            std::os::unix::fs::symlink(&target, moved.join("heartbeat")).unwrap();
        }
    });

    let result = acquire_with_mode(
        &session_path,
        &clock,
        &no_op_keeper(),
        false,
        &host(MACHINE),
    );

    match result {
        Err(AcquireError::Io(error)) => assert_eq!(error.raw_os_error(), Some(libc::ELOOP)),
        other => panic!("expected Io(ELOOP), got {other:?}"),
    }
    assert_eq!(
        clock.sleep_count(),
        1,
        "the first failed poll ends the wait"
    );
    assert!(
        !dir_path.join("epoch-2").exists(),
        "no takeover was attempted"
    );
}
