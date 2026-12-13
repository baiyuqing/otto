//! Tests for `move_aside_event_segment`: the takeover step that fences the
//! newest event log segment of the old epoch.

use super::event_segment::move_aside_event_segment;
use super::same_host_tests::{MACHINE, dead_process, host, record, session_held_by};
use super::tests::{FakeClock, no_op_keeper};
use super::*;

use crate::event_log::naming::segment_file_name;
use crate::event_log::{EventLog, Offset};

const COMPLETE: &[u8] = b"{\"a\":1}\n{\"a\":2}\n";
const TORN: &[u8] = b"{\"a\":3, incomplete";

fn turn(n: u8) -> String {
    format!("{n:032x}")
}

struct Setup {
    _tmp: tempfile::TempDir,
    session_path: PathBuf,
    dir_path: PathBuf,
    events_dir: PathBuf,
}

impl Setup {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let session_path = tmp.path().join("s.jsonl");
        create_lease_dir(&session_path, 6).unwrap();
        let dir_path = lease_dir(&session_path);
        let events_dir = session_path.with_extension("events");
        Self {
            _tmp: tmp,
            session_path,
            dir_path,
            events_dir,
        }
    }

    fn name(&self, segment: u64, n: u8) -> String {
        segment_file_name(segment, &turn(n))
    }

    fn write_segment(&self, segment: u64, n: u8, bytes: &[u8]) -> PathBuf {
        std::fs::create_dir_all(&self.events_dir).unwrap();
        let path = self.events_dir.join(self.name(segment, n));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn fenced(&self, epoch: u64, segment: u64, n: u8) -> PathBuf {
        self.dir_path
            .join(format!("fenced-{epoch}.{}", self.name(segment, n)))
    }

    fn move_aside(&self, epoch: u64) -> std::io::Result<()> {
        move_aside_event_segment(&self.session_path, &self.dir_path, epoch)
    }
}

fn with_torn(complete: &[u8]) -> Vec<u8> {
    [complete, TORN].concat()
}

#[test]
fn the_newest_segment_is_fenced_and_restored_with_only_complete_records() {
    use std::os::unix::fs::PermissionsExt;
    let setup = Setup::new();
    let older = setup.write_segment(1, 1, COMPLETE);
    let newest = setup.write_segment(2, 2, &with_torn(COMPLETE));

    setup.move_aside(1).unwrap();

    assert_eq!(
        std::fs::read(setup.fenced(1, 2, 2)).unwrap(),
        with_torn(COMPLETE),
        "the fenced copy keeps every byte"
    );
    assert_eq!(std::fs::read(&newest).unwrap(), COMPLETE);
    let mode = std::fs::metadata(&newest).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "the restored segment is owner-only");
    assert_eq!(
        std::fs::read(&older).unwrap(),
        COMPLETE,
        "older segments stay"
    );
    assert!(!setup.fenced(1, 1, 1).exists());
    let leftovers: Vec<_> = std::fs::read_dir(&setup.events_dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("restore.tmp-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn a_stale_writer_descriptor_does_not_reach_the_restored_segment() {
    use std::io::Write;
    let setup = Setup::new();
    let newest = setup.write_segment(1, 1, COMPLETE);
    let mut stale = std::fs::OpenOptions::new()
        .append(true)
        .open(&newest)
        .unwrap();

    setup.move_aside(1).unwrap();
    stale.write_all(b"{\"late\":true}\n").unwrap();
    stale.sync_all().unwrap();

    assert_eq!(std::fs::read(&newest).unwrap(), COMPLETE);
    assert_eq!(
        std::fs::read(setup.fenced(1, 1, 1)).unwrap(),
        [COMPLETE, b"{\"late\":true}\n"].concat()
    );
}

#[test]
fn a_fence_interrupted_after_the_rename_is_completed_by_the_retry() {
    let setup = Setup::new();
    setup.write_segment(1, 1, COMPLETE);
    // An earlier attempt at epoch 1 renamed segment 2 and stopped.
    std::fs::write(setup.fenced(1, 2, 2), with_torn(COMPLETE)).unwrap();

    // The retry runs at a later epoch and must restore from the old copy
    // instead of fencing segment 1.
    setup.move_aside(2).unwrap();

    assert_eq!(
        std::fs::read(setup.events_dir.join(setup.name(2, 2))).unwrap(),
        COMPLETE
    );
    assert!(!setup.fenced(2, 1, 1).exists(), "segment 1 is not fenced");
    assert!(!setup.fenced(2, 2, 2).exists());
    assert_eq!(
        std::fs::read(setup.fenced(1, 2, 2)).unwrap(),
        with_torn(COMPLETE)
    );
    assert_eq!(
        std::fs::read(setup.events_dir.join(setup.name(1, 1))).unwrap(),
        COMPLETE
    );
}

#[test]
fn the_retry_also_completes_when_the_log_directory_holds_no_segment_or_is_gone() {
    for remove_directory in [false, true] {
        let setup = Setup::new();
        setup.write_segment(1, 1, with_torn(COMPLETE).as_slice());
        // The only segment was renamed; the earlier attempt stopped.
        std::fs::rename(
            setup.events_dir.join(setup.name(1, 1)),
            setup.fenced(1, 1, 1),
        )
        .unwrap();
        if remove_directory {
            std::fs::remove_dir(&setup.events_dir).unwrap();
        }

        setup.move_aside(1).unwrap();

        assert_eq!(
            std::fs::read(setup.events_dir.join(setup.name(1, 1))).unwrap(),
            COMPLETE,
            "directory removed: {remove_directory}"
        );
    }
}

#[test]
fn a_second_takeover_fences_the_restored_segment_again_under_its_own_epoch() {
    let setup = Setup::new();
    let newest = setup.write_segment(1, 1, &with_torn(COMPLETE));
    setup.move_aside(1).unwrap();
    // The new holder appended before it was stopped in turn.
    std::fs::write(&newest, [COMPLETE, b"{\"a\":9}\n"].concat()).unwrap();

    setup.move_aside(2).unwrap();

    assert_eq!(
        std::fs::read(setup.fenced(2, 1, 1)).unwrap(),
        [COMPLETE, b"{\"a\":9}\n"].concat()
    );
    assert_eq!(
        std::fs::read(setup.fenced(1, 1, 1)).unwrap(),
        with_torn(COMPLETE)
    );
    assert_eq!(
        std::fs::read(&newest).unwrap(),
        [COMPLETE, b"{\"a\":9}\n"].concat()
    );
}

#[test]
fn a_missing_or_empty_event_log_directory_is_not_an_error() {
    let setup = Setup::new();
    setup.move_aside(1).unwrap();
    assert!(!setup.events_dir.exists(), "nothing is created");

    std::fs::create_dir(&setup.events_dir).unwrap();
    std::fs::write(setup.events_dir.join("notes.txt"), b"x").unwrap();
    setup.move_aside(1).unwrap();
    let fenced: Vec<_> = std::fs::read_dir(&setup.dir_path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("fenced-"))
        .collect();
    assert!(fenced.is_empty(), "{fenced:?}");
}

#[test]
fn an_oversized_segment_is_rejected_and_left_in_place() {
    let setup = Setup::new();
    let newest = setup.write_segment(1, 1, b"");
    let oversized = otto_core::session::MAX_SESSION_FILE_BYTES as u64 + 1;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&newest)
        .unwrap()
        .set_len(oversized)
        .unwrap();

    let error = setup.move_aside(1).unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(std::fs::metadata(&newest).unwrap().len(), oversized);
    assert!(!setup.fenced(1, 1, 1).exists());
}

#[test]
fn a_symbolic_link_for_the_event_log_directory_is_refused() {
    let setup = Setup::new();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join(setup.name(1, 1)), COMPLETE).unwrap();
    std::os::unix::fs::symlink(outside.path(), &setup.events_dir).unwrap();

    let error = setup.move_aside(1).unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    assert!(outside.path().join(setup.name(1, 1)).exists());
    assert!(!setup.fenced(1, 1, 1).exists());
}

#[test]
fn takeover_of_a_dead_holder_fences_the_segment_and_the_log_then_ends_the_turn() {
    let tmp = tempfile::tempdir().unwrap();
    let (pid, started) = dead_process();
    let session_path = session_held_by(tmp.path(), &record(pid, &started, MACHINE));
    let events_dir = session_path.with_extension("events");
    std::fs::create_dir(&events_dir).unwrap();
    let name = segment_file_name(1, &turn(1));
    let delta = b"{\"type\":\"text_delta\",\"text\":\"a\"}\n";
    std::fs::write(
        events_dir.join(&name),
        [delta.as_slice(), b"{\"type\":\"te"].concat(),
    )
    .unwrap();

    let clock = FakeClock::new();
    let (lease, _) = acquire_with_mode(
        &session_path,
        &clock,
        &no_op_keeper(),
        false,
        &host(MACHINE),
    )
    .unwrap();

    let fenced = lease_dir(&session_path).join(format!("fenced-1.{name}"));
    assert_eq!(
        std::fs::read(fenced).unwrap(),
        [delta.as_slice(), b"{\"type\":\"te"].concat()
    );
    assert_eq!(std::fs::read(events_dir.join(&name)).unwrap(), delta);
    let log = EventLog::open(
        &session_path,
        Some(Arc::clone(&lease) as Arc<dyn crate::WriterOwnership>),
        None,
    )
    .unwrap();
    let all = log.read(Offset::new(1, 0), 1 << 20).unwrap();
    let records: Vec<_> = all
        .bytes
        .split(|b| *b == b'\n')
        .filter(|r| !r.is_empty())
        .collect();
    assert_eq!(records.len(), 2);
    let last: serde_json::Value = serde_json::from_slice(records[1]).unwrap();
    assert_eq!(last["type"], "turn_end");
    assert_eq!(last["status"], "interrupted");
}
