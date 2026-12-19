//! Opening the log and starting a segment: the session directory lookup,
//! a segment that disappears during the scan, the event log directory
//! created by someone else, retention open errors, segment number
//! exhaustion, and building the record index of reopened segments.

use std::sync::Arc;

use otto_faults::files::{FaultyFileDriver, FileOp};
use otto_faults::{Fault, FaultError, FaultPlan, Filter, Rule, Trigger};
use otto_fs::PosixDriver;

use super::*;

/// `turn(1)` as a static string, for a fault filter.
const TURN_1: &str = "00000000000000000000000000000001";

fn faulty_open(
    session: &Path,
    rule: Rule<FileOp>,
    retention: Option<Duration>,
) -> (Result<EventLog, EventLogError>, Arc<FaultPlan<FileOp>>) {
    let plan = FaultPlan::new(vec![rule]);
    let driver = FaultyFileDriver::new(Arc::new(PosixDriver), Arc::clone(&plan));
    let log = EventLog::open_with_driver(Arc::new(driver), session, None, retention);
    (log, plan)
}

fn io_op(error: EventLogError) -> (&'static str, std::io::Error) {
    match error {
        EventLogError::Io { op, source } => (op, source),
        other => panic!("expected an I/O error, got {other:?}"),
    }
}

#[test]
fn a_bare_session_file_name_opens_the_current_directory() {
    // The session directory of `s.jsonl` is ".". The fault stops the open
    // there, so nothing in the current directory is read or written.
    let rule = Rule::new(
        FileOp::OpenRoot,
        Trigger::Always,
        Fault::Before(FaultError::Os(libc::EIO)),
    )
    .filter(Filter::NameSuffix("."));
    let (log, plan) = faulty_open(Path::new("s.jsonl"), rule, None);
    let (op, source) = io_op(log.expect_err("the fault reaches the caller"));
    assert_eq!(op, "open session directory");
    assert_eq!(source.raw_os_error(), Some(libc::EIO));
    plan.assert_all_fired();
}

#[test]
fn a_session_directory_that_is_a_file_fails_the_open() {
    let fixture = Fixture::new();
    let file = fixture.dir.path().join("file");
    fs::write(&file, b"").expect("file");
    let error = EventLog::open(&file.join("s.jsonl"), None, None).expect_err("not a directory");
    let (op, source) = io_op(error);
    assert_eq!(op, "open session directory");
    assert_eq!(source.raw_os_error(), Some(libc::ENOTDIR));
}

#[test]
fn a_segment_deleted_between_the_listing_and_its_open_is_left_out() {
    let fixture = Fixture::new();
    {
        let log = fixture.open();
        finished_turn(&log, 1, &[delta("a")]);
        finished_turn(&log, 2, &[delta("b")]);
    }
    let rule = Rule::new(
        FileOp::OpenJournal,
        Trigger::Nth(1),
        Fault::Before(FaultError::Os(libc::ENOENT)),
    )
    .filter(Filter::NameContains(TURN_1));
    let (log, plan) = faulty_open(&fixture.session, rule, None);
    let log = log.expect("open");
    plan.assert_all_fired();
    assert_eq!(log.oldest(), Offset::new(2, 0));
    assert_eq!(log.turn_segment(&turn(1)), None);
    assert_eq!(log.turn_segment(&turn(2)), Some(2));
}

#[test]
fn an_event_log_directory_created_after_the_open_is_used() {
    let fixture = Fixture::new();
    let log = fixture.open();
    fs::create_dir(fixture.events_dir()).expect("created by another opener");
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    writer.append(&[turn_end("ok")]).expect("append");
    assert!(fixture.segment_path(1, &turn(1)).is_file());
}

#[test]
fn a_failed_directory_create_is_reported_as_such() {
    let fixture = Fixture::new();
    let rule = Rule::new(
        FileOp::CreateDirectory,
        Trigger::Always,
        Fault::Before(FaultError::Os(libc::EACCES)),
    );
    let (log, plan) = faulty_open(&fixture.session, rule, None);
    let log = log.expect("open");
    let (op, source) = io_op(log.begin_segment(&turn(1)).expect_err("create fails"));
    assert_eq!(op, "create directory");
    assert_eq!(source.raw_os_error(), Some(libc::EACCES));
    plan.assert_all_fired();
    assert!(!fixture.events_dir().exists());
}

/// Two ended segments, of turns 1 and 2.
fn two_turns(fixture: &Fixture) {
    let log = fixture.open();
    finished_turn(&log, 1, &[delta("old")]);
    finished_turn(&log, 2, &[delta("new")]);
}

/// A fault on the second open of segment 1: the first is the scan at open,
/// the second is retention in `begin_segment`.
fn retention_open_fault(errno: i32) -> Rule<FileOp> {
    Rule::new(
        FileOp::OpenJournal,
        Trigger::Nth(2),
        Fault::Before(FaultError::Os(errno)),
    )
    .filter(Filter::NameContains(TURN_1))
}

const DAY: Duration = Duration::from_secs(24 * 3600);

#[test]
fn retention_drops_a_segment_that_is_already_gone_without_an_error() {
    let fixture = Fixture::new();
    two_turns(&fixture);
    let (log, plan) = faulty_open(
        &fixture.session,
        retention_open_fault(libc::ENOENT),
        Some(DAY),
    );
    let log = log.expect("open");
    let _writer = log.begin_segment(&turn(3)).expect("begin");
    plan.assert_all_fired();
    assert_eq!(log.take_retention_error(), None);
    assert_eq!(log.turn_segment(&turn(1)), None);
    assert_eq!(log.oldest(), Offset::new(2, 0));
}

#[test]
fn retention_keeps_a_segment_it_cannot_open_and_reports_the_error() {
    let fixture = Fixture::new();
    two_turns(&fixture);
    let (log, plan) = faulty_open(&fixture.session, retention_open_fault(libc::EIO), Some(DAY));
    let log = log.expect("open");
    let _writer = log.begin_segment(&turn(3)).expect("begin");
    plan.assert_all_fired();
    let error = log.take_retention_error().expect("the error is kept");
    assert!(error.starts_with("event log open segment: "), "{error}");
    assert_eq!(log.turn_segment(&turn(1)), Some(1));
    assert_eq!(log.oldest(), Offset::new(1, 0));
}

/// An ended segment numbered `segment`, written by hand.
fn ended_segment(fixture: &Fixture, segment: u64, turn_id: &str) {
    fs::create_dir_all(fixture.events_dir()).expect("events dir");
    fs::write(
        fixture.segment_path(segment, turn_id),
        framed(&[turn_end("ok")]),
    )
    .expect("segment");
}

#[test]
fn segment_numbers_end_at_sixteen_nines() {
    let fixture = Fixture::new();
    ended_segment(&fixture, 9_999_999_999_999_998, &turn(1));
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(2)).expect("the last number");
    assert_eq!(writer.segment(), 9_999_999_999_999_999);
    writer.append(&[turn_end("ok")]).expect("end");

    let result = log.begin_segment(&turn(3));

    match result {
        Err(EventLogError::Corrupt(message)) => {
            assert_eq!(message, "segment numbers are exhausted")
        }
        other => panic!("expected exhaustion, got {other:?}"),
    }
    assert_eq!(fs::read_dir(fixture.events_dir()).expect("dir").count(), 2);
}

#[test]
fn a_reopened_segment_longer_than_one_read_block_is_indexed_for_turn_reads() {
    let fixture = Fixture::new();
    // 300 records of 1 KiB: past one 64 KiB block and past one index stride.
    let records: Vec<Vec<u8>> = (0..300)
        .map(|n| delta(&format!("{n:04}{}", "p".repeat(990))))
        .collect();
    {
        let log = fixture.open();
        finished_turn(&log, 1, &records);
    }
    let log = fixture.open();

    let chunk = log.read_turn(&turn(1), 257, usize::MAX).expect("read turn");

    assert_eq!(chunk.first_sequence, 257);
    assert_eq!(chunk.count, 44, "records 257..299 and the turn_end");
    assert_eq!(split(&chunk.bytes)[0], records[257]);
    assert!(chunk.ended && chunk.at_end);
}

#[test]
fn turn_reads_index_the_segment_of_that_turn_when_two_segments_have_equal_ends() {
    let fixture = Fixture::new();
    {
        let log = fixture.open();
        finished_turn(&log, 1, &[delta("same")]);
        finished_turn(&log, 2, &[delta("same")]);
    }
    let log = fixture.open();

    let chunk = log.read_turn(&turn(2), 0, usize::MAX).expect("read turn 2");

    assert_eq!(chunk.count, 2);
    assert_eq!(split(&chunk.bytes), [delta("same"), turn_end("ok")]);
}
