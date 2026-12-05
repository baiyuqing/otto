use std::sync::Arc;

use otto_faults::files::{FaultyFileDriver, FileOp};
use otto_faults::{Fault, FaultError, FaultPlan, Filter, Rule, Trigger};
use otto_platform::fsops::PosixDriver;

use super::*;

const EIO: FaultError = FaultError::Os(libc::EIO);

fn faulty(fixture: &Fixture, rules: Vec<Rule<FileOp>>) -> (EventLog, Arc<FaultPlan<FileOp>>) {
    let plan = FaultPlan::new(rules);
    let driver = FaultyFileDriver::new(Arc::new(PosixDriver), Arc::clone(&plan));
    let log =
        EventLog::open_with_driver(Arc::new(driver), &fixture.session, None, None).expect("open");
    (log, plan)
}

fn segment_rule(op: FileOp, trigger: Trigger, fault: Fault) -> Rule<FileOp> {
    Rule::new(op, trigger, fault).filter(Filter::NameContains(".jsonl"))
}

fn len(fixture: &Fixture, segment: u64, turn_id: &str) -> u64 {
    fs::metadata(fixture.segment_path(segment, turn_id))
        .expect("segment")
        .len()
}

#[test]
fn a_failed_write_keeps_the_durable_end_and_no_later_write_reaches_the_file() {
    let fixture = Fixture::new();
    let (log, plan) = faulty(
        &fixture,
        vec![segment_rule(
            FileOp::Write,
            Trigger::Nth(2),
            Fault::Before(EIO),
        )],
    );
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let end = writer.append(&[delta("kept")]).expect("first append");

    let failed = writer.append(&[delta("lost")]);

    assert!(
        matches!(failed, Err(EventLogError::Io { .. })),
        "{failed:?}"
    );
    assert_eq!(writer.state(), WriterState::Failed);
    assert_eq!(log.tail(), end);
    assert_eq!(len(&fixture, 1, &turn(1)), end.position);
    let again = writer.append(&[delta("again")]);
    assert!(
        matches!(again, Err(EventLogError::WriterFailed)),
        "{again:?}"
    );
    assert_eq!(len(&fixture, 1, &turn(1)), end.position);
    assert_eq!(plan.fired().len(), 1);
    plan.assert_all_fired();

    // The next turn gets a new segment and readers continue into it.
    let mut next = log.begin_segment(&turn(2)).expect("next segment");
    next.append(&[delta("fresh")]).expect("append");
    let chunks = read_to_tail(&log, Offset::new(1, 0), 1 << 20);
    let seen: Vec<_> = chunks
        .iter()
        .flat_map(|chunk| split(&chunk.bytes))
        .collect();
    assert_eq!(seen, [delta("kept"), delta("fresh")]);
}

#[test]
fn a_failed_sync_leaves_written_bytes_unreadable_and_is_not_retried() {
    let fixture = Fixture::new();
    let (log, plan) = faulty(
        &fixture,
        vec![segment_rule(
            FileOp::FileSync,
            Trigger::FromNth(2),
            Fault::Before(EIO),
        )],
    );
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let end = writer.append(&[delta("synced")]).expect("first append");

    let failed = writer.append(&[delta("unsynced")]);

    assert!(
        matches!(failed, Err(EventLogError::Io { .. })),
        "{failed:?}"
    );
    assert_eq!(writer.state(), WriterState::Failed);
    assert!(
        len(&fixture, 1, &turn(1)) > end.position,
        "the bytes reached the file but were not synced"
    );
    assert_eq!(log.tail(), end, "the durable end did not move");
    let at_end = log.read(end, 1 << 20).expect("read at the durable end");
    assert_eq!((at_end.records, at_end.bytes.len()), (0, 0));
    let beyond = log.read(Offset::new(1, end.position + 1), 1 << 20);
    assert!(matches!(beyond, Err(ReadError::Invalid)), "{beyond:?}");
    let all = log.read(Offset::new(1, 0), 1 << 20).expect("read all");
    assert_eq!(split(&all.bytes), [delta("synced")]);

    let file_len = len(&fixture, 1, &turn(1));
    assert!(matches!(
        writer.append(&[delta("more")]),
        Err(EventLogError::WriterFailed)
    ));
    assert_eq!(
        len(&fixture, 1, &turn(1)),
        file_len,
        "nothing more is written"
    );
    assert_eq!(
        plan.fired().len(),
        1,
        "fsync was not retried on the descriptor"
    );
    plan.assert_all_fired();
}

#[test]
fn a_torn_write_is_never_readable_and_the_next_open_removes_it() {
    let fixture = Fixture::new();
    let (log, plan) = faulty(
        &fixture,
        vec![segment_rule(
            FileOp::Write,
            Trigger::Nth(2),
            Fault::Short {
                keep: 10,
                error: EIO,
            },
        )],
    );
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let end = writer.append(&[delta("whole")]).expect("first append");

    assert!(writer.append(&[delta("torn")]).is_err());

    assert_eq!(len(&fixture, 1, &turn(1)), end.position + 10);
    assert_eq!(log.tail(), end);
    assert!(matches!(
        log.read(Offset::new(1, end.position + 5), 64),
        Err(ReadError::Invalid)
    ));
    plan.assert_all_fired();

    drop(writer);
    drop(log);
    let reopened = fixture.open();
    let all = reopened.read(Offset::new(1, 0), 1 << 20).expect("read");
    let records = split(&all.bytes);
    assert_eq!(records[0], delta("whole"));
    assert_eq!(
        records.len(),
        2,
        "the torn bytes are gone, one record is added"
    );
    assert_eq!(
        reopened.read(end, 1 << 20).expect("old offset").records,
        1,
        "an offset handed out before the failure is still valid"
    );
}

#[test]
fn a_failed_directory_sync_removes_the_new_segment_and_frees_the_writer_slot() {
    let fixture = Fixture::new();
    let (log, plan) = faulty(
        &fixture,
        vec![
            Rule::new(FileOp::RootSync, Trigger::Nth(1), Fault::Before(EIO))
                .filter(Filter::NameContains(".events")),
        ],
    );

    let failed = log.begin_segment(&turn(1));

    assert!(
        matches!(failed, Err(EventLogError::Io { .. })),
        "{failed:?}"
    );
    assert!(!fixture.segment_path(1, &turn(1)).exists());
    assert_eq!(log.tail(), Offset::new(1, 0));
    let writer = log
        .begin_segment(&turn(2))
        .expect("begin after the failure");
    assert_eq!(writer.segment(), 1, "the failed number was never used");
    plan.assert_all_fired();
}

#[test]
fn a_failed_sync_while_recovering_is_an_error_and_the_next_open_recovers() {
    let fixture = Fixture::new();
    let plain = fixture.open();
    let mut writer = plain.begin_segment(&turn(1)).expect("begin");
    writer.append(&[delta("a")]).expect("append");
    drop(writer);
    drop(plain);
    let plan = FaultPlan::new(vec![segment_rule(
        FileOp::FileSync,
        Trigger::Nth(1),
        Fault::Before(EIO),
    )]);
    let driver = FaultyFileDriver::new(Arc::new(PosixDriver), Arc::clone(&plan));

    let result = EventLog::open_with_driver(Arc::new(driver), &fixture.session, None, None);

    assert!(
        matches!(result, Err(EventLogError::Io { .. })),
        "{result:?}"
    );
    plan.assert_all_fired();
    let recovered = fixture.open();
    let all = recovered.read(Offset::new(1, 0), 1 << 20).expect("read");
    let records = split(&all.bytes);
    assert_eq!(records.len(), 2);
    assert_eq!(records[0], delta("a"));
}

#[test]
fn a_segment_that_retention_cannot_delete_does_not_stop_the_next_turn() {
    let fixture = Fixture::new();
    {
        let log = fixture.open();
        finished_turn(&log, 1, &[delta("old")]);
        finished_turn(&log, 2, &[delta("new")]);
    }
    age(&fixture.segment_path(1, &turn(1)), 2 * 24 * 3600);
    let plan = FaultPlan::new(vec![segment_rule(
        FileOp::RemoveJournal,
        Trigger::Nth(1),
        Fault::Before(EIO),
    )]);
    let driver = FaultyFileDriver::new(Arc::new(PosixDriver), Arc::clone(&plan));
    let log = EventLog::open_with_driver(
        Arc::new(driver),
        &fixture.session,
        None,
        Some(Duration::from_secs(24 * 3600)),
    )
    .expect("open");

    let mut writer = log
        .begin_segment(&turn(3))
        .expect("the turn begins although the delete failed");

    assert_eq!(writer.segment(), 3);
    assert!(
        fixture.segment_path(1, &turn(1)).exists(),
        "the segment that could not be deleted is kept"
    );
    assert_eq!(log.oldest(), Offset::new(1, 0));
    let error = log.take_retention_error().expect("the failure is reported");
    assert!(error.contains("remove segment"), "{error}");
    assert_eq!(log.take_retention_error(), None, "reported once");
    plan.assert_all_fired();

    // The next turn deletes it.
    writer.append(&[turn_end("ok")]).expect("end");
    let _next = log.begin_segment(&turn(4)).expect("begin");
    assert!(!fixture.segment_path(1, &turn(1)).exists());
    assert_eq!(log.take_retention_error(), None);
    assert_eq!(log.oldest(), Offset::new(2, 0));
}
