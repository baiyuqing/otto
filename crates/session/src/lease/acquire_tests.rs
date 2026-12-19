//! Tests for `acquire_with_mode`: the length of the liveness wait, how a
//! failed epoch-marker create is reported, and `pending_wait` on this host.

use super::same_host_tests::{MACHINE, host};
use super::tests::{FakeClock, no_op_keeper};
use super::*;
use std::os::unix::fs::PermissionsExt;

/// Sets `path` to `mode` and restores 0o700 when dropped, so a failed
/// assertion does not leave an unwritable directory behind.
struct Mode(PathBuf);

impl Mode {
    fn set(path: &Path, mode: u32) -> Self {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        Mode(path.to_path_buf())
    }

    fn restore(&self) {
        std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

impl Drop for Mode {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }
}

/// A session whose epoch-1 holder on another host never renews.
fn session_held_elsewhere(tmp: &Path, lease_seconds: u64) -> PathBuf {
    let session_path = tmp.join("s.jsonl");
    create_lease_dir(&session_path, lease_seconds).unwrap();
    let dir = fsops::open_dir_no_follow(&lease_dir(&session_path)).unwrap();
    create_epoch_marker(&dir, 1).unwrap();
    let record = HeartbeatRecord {
        epoch: 1,
        host: "other-host".into(),
        pid: 4242,
        released: false,
        seq: 9,
        ..Default::default()
    };
    write_heartbeat_record(&dir, &record).unwrap();
    session_path
}

fn acquire(session_path: &Path, clock: &FakeClock) -> Result<(Arc<Lease>, Acquired), AcquireError> {
    acquire_with_mode(session_path, clock, &no_op_keeper(), false, &host(MACHINE))
}

#[test]
fn the_wait_polls_once_a_second_for_7l_over_6() {
    for (lease_seconds, polls) in [(6, 7), (12, 14)] {
        let tmp = tempfile::tempdir().unwrap();
        let session_path = session_held_elsewhere(tmp.path(), lease_seconds);
        let clock = FakeClock::new();

        let (lease, acquired) = acquire(&session_path, &clock).unwrap();

        assert_eq!(clock.sleep_count(), polls, "L = {lease_seconds} s");
        assert_eq!(clock.now(), Duration::from_secs(polls.into()));
        assert_eq!(lease.epoch(), 2);
        assert_eq!(
            acquired,
            Acquired::TakenOver(Holder {
                epoch: 1,
                host: "other-host".into(),
                pid: 4242,
            })
        );
    }
}

#[test]
fn a_marker_created_by_another_acquirer_during_the_wait_is_a_race() {
    let tmp = tempfile::tempdir().unwrap();
    let session_path = session_held_elsewhere(tmp.path(), 6);
    let dir_path = lease_dir(&session_path);
    let marker_dir = fsops::open_dir_no_follow(&dir_path).unwrap();
    // The other acquirer creates epoch-2 but has not written its heartbeat,
    // so the heartbeat bytes stay unchanged for the whole window.
    let clock = FakeClock::with_on_sleep(move || {
        let _ = create_epoch_marker(&marker_dir, 2);
    });

    let error = acquire(&session_path, &clock).unwrap_err();

    assert!(matches!(error, AcquireError::Raced(2)), "{error:?}");
    assert!(!dir_path.join("epoch-3").exists());
}

#[test]
fn a_failed_create_of_the_next_marker_is_an_io_error() {
    let tmp = tempfile::tempdir().unwrap();
    let session_path = session_held_elsewhere(tmp.path(), 6);
    let dir_path = lease_dir(&session_path);
    let chmod_path = dir_path.clone();
    let mode = Arc::new(Mutex::new(None));
    let held = Arc::clone(&mode);
    // During the wait the lease directory becomes read-only, so the create of
    // `epoch-2` fails with EACCES.
    let clock = FakeClock::with_on_sleep(move || {
        held.lock()
            .unwrap()
            .get_or_insert_with(|| Mode::set(&chmod_path, 0o500));
    });

    let result = acquire(&session_path, &clock);
    if let Some(mode) = mode.lock().unwrap().as_ref() {
        mode.restore();
    }

    match result {
        Err(AcquireError::Io(error)) => assert_eq!(error.raw_os_error(), Some(libc::EACCES)),
        other => panic!("expected Io(EACCES), got {other:?}"),
    }
    assert!(!dir_path.join("epoch-2").exists());
}

#[test]
fn a_failed_create_of_the_first_marker_is_an_io_error() {
    let tmp = tempfile::tempdir().unwrap();
    let session_path = tmp.path().join("s.jsonl");
    create_lease_dir(&session_path, 6).unwrap();
    let dir_path = lease_dir(&session_path);
    let mode = Mode::set(&dir_path, 0o500);

    let result = acquire(&session_path, &FakeClock::new());
    mode.restore();

    match result {
        Err(AcquireError::Io(error)) => assert_eq!(error.raw_os_error(), Some(libc::EACCES)),
        other => panic!("expected Io(EACCES), got {other:?}"),
    }
    assert!(!dir_path.join("epoch-1").exists());
}

#[test]
fn pending_wait_reports_a_holder_on_another_host() {
    let tmp = tempfile::tempdir().unwrap();
    let session_path = session_held_elsewhere(tmp.path(), 6);

    assert_eq!(
        pending_wait(&session_path).unwrap(),
        Some(LeaseWait {
            seconds: 7,
            host: "other-host".into(),
            pid: 4242,
        })
    );
}
