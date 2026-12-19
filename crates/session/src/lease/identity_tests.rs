//! Tests for the host and machine identity a lease records, the lease
//! directory type check, the real acquisition clock, and the
//! `WriterOwnership` adapter.

use super::tests::{FakeClock, no_op_keeper};
use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn is_lease_managed_classifies_each_kind_of_lease_path() {
    let tmp = tempfile::tempdir().unwrap();
    let session = tmp.path().join("s.jsonl");
    assert!(!is_lease_managed(&session).unwrap(), "no lease path");

    std::fs::create_dir(lease_dir(&session)).unwrap();
    assert!(is_lease_managed(&session).unwrap(), "a plain directory");
    std::fs::remove_dir(lease_dir(&session)).unwrap();

    std::fs::write(lease_dir(&session), b"").unwrap();
    let error = is_lease_managed(&session).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .ends_with("s.lease exists but is not a directory"),
        "{error}"
    );
    std::fs::remove_file(lease_dir(&session)).unwrap();

    let target = tmp.path().join("target");
    std::fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, lease_dir(&session)).unwrap();
    let error = is_lease_managed(&session).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        error
            .to_string()
            .ends_with("s.lease is a symlink, not a lease directory"),
        "{error}"
    );
}

#[test]
fn is_lease_managed_reports_an_error_other_than_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("file");
    std::fs::write(&file, b"").unwrap();
    // `file/s.lease` fails with ENOTDIR, not ENOENT: the lease state is
    // unknown, so it is not reported as absent.
    let error = is_lease_managed(&file.join("s.jsonl")).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ENOTDIR));
}

/// The node name from `uname(2)`, which on Linux and macOS is the same
/// name `gethostname(2)` returns.
fn uname_nodename() -> String {
    let mut name = std::mem::MaybeUninit::<libc::utsname>::zeroed();
    // SAFETY: `name` is a writable utsname; uname fills it on success.
    assert_eq!(unsafe { libc::uname(name.as_mut_ptr()) }, 0);
    // SAFETY: uname succeeded, and `nodename` is NUL-terminated.
    let name = unsafe { name.assume_init() };
    let node = unsafe { std::ffi::CStr::from_ptr(name.nodename.as_ptr()) };
    node.to_string_lossy().into_owned()
}

#[test]
fn local_hostname_is_the_system_node_name() {
    let expected = uname_nodename();
    assert!(!expected.is_empty());
    assert_eq!(local_hostname(), expected);
}

#[cfg(target_os = "macos")]
#[test]
fn local_machine_id_is_a_lowercase_hyphenated_uuid() {
    let id = local_machine_id();
    assert_eq!(id.len(), 36, "{id:?}");
    for (index, byte) in id.bytes().enumerate() {
        if matches!(index, 8 | 13 | 18 | 23) {
            assert_eq!(byte, b'-', "{id:?}");
        } else {
            assert!(matches!(byte, b'0'..=b'9' | b'a'..=b'f'), "{id:?}");
        }
    }
    assert_eq!(read_machine_id(), id, "read once and cached unchanged");
}

#[cfg(target_os = "linux")]
#[test]
fn local_machine_id_is_the_trimmed_machine_id_file() {
    let expected = ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .map(|text| text.trim().to_string())
        .find(|id| !id.is_empty() && id.len() <= 64)
        .unwrap_or_default();
    assert_eq!(local_machine_id(), expected);
}

#[test]
fn real_clock_advances_by_at_least_the_time_slept() {
    let clock = RealClock;
    let before = clock.now();
    clock.sleep(Duration::from_millis(100));
    let slept = clock.now() - before;
    assert!(slept >= Duration::from_millis(100), "{slept:?}");
}

#[test]
fn lease_debug_shows_epoch_host_pid_and_duration() {
    let tmp = tempfile::tempdir().unwrap();
    let lease = Lease::for_test_with_duration(tmp.path(), 9);
    let text = format!("{lease:?}");
    let pid = std::process::id();
    assert_eq!(
        text,
        format!("Lease {{ epoch: 1, host: \"test-host\", pid: {pid}, duration_secs: 9, .. }}")
    );
}

#[test]
fn writer_ownership_release_writes_a_released_heartbeat() {
    let tmp = tempfile::tempdir().unwrap();
    let lease = Lease::for_test(tmp.path());
    crate::WriterOwnership::release(&*lease).unwrap();
    let dir = fsops::open_dir_no_follow(tmp.path()).unwrap();
    let heartbeat = read_heartbeat(&dir).unwrap().expect("heartbeat record");
    assert!(heartbeat.released);
}

#[test]
fn writer_ownership_release_reports_a_failed_heartbeat_write() {
    let tmp = tempfile::tempdir().unwrap();
    let lease = Lease::for_test(tmp.path());
    lease.fail_renewal_for_test();
    assert_eq!(
        crate::WriterOwnership::release(&*lease),
        Err("injected renewal failure (test)".to_string())
    );
}

#[test]
fn acquire_reports_an_epoch_marker_write_error_as_io_not_a_race() {
    // Root ignores directory permissions; the scenario cannot be built there.
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let session_path = tmp.path().join("s.jsonl");
    create_lease_dir(&session_path, 6).unwrap();
    let dir_path = lease_dir(&session_path);
    std::fs::set_permissions(&dir_path, std::fs::Permissions::from_mode(0o500)).unwrap();
    let result = acquire_with(&session_path, &FakeClock::new(), &no_op_keeper());
    std::fs::set_permissions(&dir_path, std::fs::Permissions::from_mode(0o700)).unwrap();
    match result {
        Err(AcquireError::Io(error)) => {
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied)
        }
        other => panic!("expected an I/O error, got {other:?}"),
    }
    assert!(!dir_path.join("epoch-1").exists());
}
