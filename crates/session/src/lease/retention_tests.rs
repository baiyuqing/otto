//! Tests for the lease checks expiry runs before deleting a lease directory:
//! `retention_member` recognizes the entries Otto writes, and
//! `retention_released` accepts only a cleanly released lease.

use super::*;

/// A lease directory with `lease.json` (L = 6 s), one marker per epoch in
/// `epochs` and a released heartbeat of the highest of them.
fn released_lease(tmp: &Path, epochs: &[u64]) -> PathBuf {
    let session_path = tmp.join("s.jsonl");
    create_lease_dir(&session_path, 6).unwrap();
    let dir_path = lease_dir(&session_path);
    let dir = fsops::open_dir_no_follow(&dir_path).unwrap();
    for epoch in epochs {
        create_epoch_marker(&dir, *epoch).unwrap();
    }
    let record = HeartbeatRecord {
        epoch: *epochs.iter().max().unwrap(),
        host: "holder-host".into(),
        pid: 4242,
        released: true,
        seq: 3,
        ..Default::default()
    };
    write_heartbeat_record(&dir, &record).unwrap();
    dir_path
}

fn check(dir_path: &Path) -> std::io::Result<()> {
    let mut names: Vec<String> = std::fs::read_dir(dir_path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let dir = fsops::open_dir_no_follow(dir_path).unwrap();
    retention_released(&dir, names.iter().map(String::as_str))
}

fn assert_not_released(result: std::io::Result<()>) {
    let error = result.unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(error.to_string(), "lease is not cleanly released");
}

#[test]
fn retention_member_accepts_only_the_names_a_lease_directory_holds() {
    let segment = crate::event_log::naming::segment_file_name(1, &"a".repeat(32));
    for name in [
        "heartbeat".to_string(),
        "lease.json".to_string(),
        "epoch-1".to_string(),
        "epoch-12".to_string(),
        "fenced-3.jsonl".to_string(),
        format!("fenced-3.{segment}"),
    ] {
        assert!(retention_member(&name), "{name} is a lease entry");
    }
    for name in [
        "epoch-0",
        "epoch-01",
        "epoch-",
        "epoch-x",
        "fenced-0.jsonl",
        "fenced-01.jsonl",
        "fenced-1.txt",
        "restore.tmp-0011223344556677",
        "notes",
    ] {
        assert!(!retention_member(name), "{name} is not a lease entry");
    }
}

#[test]
fn a_released_lease_with_fenced_files_of_earlier_epochs_is_released() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_path = released_lease(tmp.path(), &[1, 2, 3]);
    std::fs::write(dir_path.join("fenced-1.jsonl"), b"{}\n").unwrap();
    std::fs::write(dir_path.join("fenced-2.jsonl"), b"{}\n").unwrap();
    check(&dir_path).unwrap();
}

#[test]
fn a_heartbeat_that_is_not_released_is_not_released() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_path = released_lease(tmp.path(), &[1]);
    let dir = fsops::open_dir_no_follow(&dir_path).unwrap();
    let record = HeartbeatRecord {
        epoch: 1,
        released: false,
        ..Default::default()
    };
    write_heartbeat_record(&dir, &record).unwrap();
    assert_not_released(check(&dir_path));
}

#[test]
fn a_lease_json_with_zero_lease_seconds_is_not_released() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_path = released_lease(tmp.path(), &[1]);
    std::fs::write(dir_path.join("lease.json"), br#"{"lease_seconds":0}"#).unwrap();
    assert_not_released(check(&dir_path));
}

#[test]
fn a_heartbeat_without_its_fixed_size_is_not_released() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_path = released_lease(tmp.path(), &[1]);
    let path = dir_path.join("heartbeat");
    let mut bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes.len(), HEARTBEAT_SIZE);
    // The JSON still parses after one byte of padding is removed.
    bytes.remove(HEARTBEAT_SIZE - 2);
    std::fs::write(&path, &bytes).unwrap();
    assert_not_released(check(&dir_path));
}

#[test]
fn a_fenced_file_of_the_highest_epoch_is_not_released() {
    // Epoch 2 exists as a marker, so only `fenced-2.jsonl >= highest` makes
    // this directory invalid.
    let tmp = tempfile::tempdir().unwrap();
    let dir_path = released_lease(tmp.path(), &[1, 2]);
    std::fs::write(dir_path.join("fenced-2.jsonl"), b"{}\n").unwrap();
    assert_not_released(check(&dir_path));
}

#[test]
fn a_fenced_file_without_its_epoch_marker_is_not_released() {
    // Epoch 1 is below the highest epoch, so only the missing `epoch-1`
    // marker makes this directory invalid.
    let tmp = tempfile::tempdir().unwrap();
    let dir_path = released_lease(tmp.path(), &[2]);
    std::fs::write(dir_path.join("fenced-1.jsonl"), b"{}\n").unwrap();
    assert_not_released(check(&dir_path));
}

/// `lease.json` holding valid JSON padded with spaces to `len` bytes.
fn pad_lease_json(dir_path: &Path, len: usize) {
    let mut bytes = br#"{"lease_seconds":6}"#.to_vec();
    bytes.resize(len, b' ');
    std::fs::write(dir_path.join("lease.json"), bytes).unwrap();
}

#[test]
fn a_member_of_exactly_4096_bytes_is_read() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_path = released_lease(tmp.path(), &[1]);
    pad_lease_json(&dir_path, 4096);
    check(&dir_path).unwrap();
}

#[test]
fn a_member_over_4096_bytes_is_not_released() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_path = released_lease(tmp.path(), &[1]);
    pad_lease_json(&dir_path, 4097);
    assert_not_released(check(&dir_path));
}

/// A FIFO named `epoch-2` has no writer. `retention_released` opens members
/// with `O_NONBLOCK`, so the open returns at once, the read returns no bytes
/// and the marker does not parse. A blocking open would wait for a writer.
#[test]
fn a_fifo_member_is_rejected_without_blocking() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_path = released_lease(tmp.path(), &[1]);
    let fifo = dir_path.join("epoch-2");
    let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: `c_path` is a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);

    let (sender, receiver) = std::sync::mpsc::channel();
    let thread_dir = dir_path.clone();
    std::thread::spawn(move || {
        let _ = sender.send(check(&thread_dir).map_err(|error| error.to_string()));
    });
    let result = receiver.recv_timeout(Duration::from_secs(10));
    if result.is_err() {
        // Opening the write end lets a blocked reader's open return.
        let _writer = std::fs::OpenOptions::new().write(true).open(&fifo);
        panic!("retention_released blocked on a FIFO");
    }
    assert_eq!(result.unwrap(), Err("lease is not cleanly released".into()));
}
