use std::os::unix::fs::symlink;

use otto_serve_protocol::events::TURN_END_INTERRUPTED;

use super::*;

fn interrupted() -> Vec<u8> {
    serde_json::to_vec(&otto_serve_protocol::events::WireEvent::turn_end(
        TURN_END_INTERRUPTED,
        "",
    ))
    .expect("encode")
}

fn assert_interrupted_record(record: &[u8]) {
    let value: serde_json::Value = serde_json::from_slice(record).expect("JSON record");
    assert_eq!(value["type"], "turn_end");
    assert_eq!(value["status"], "interrupted");
    assert!(value.get("error").is_none(), "{value}");
}

#[test]
fn an_unended_newest_segment_loses_its_torn_line_and_gets_an_interrupted_turn_end() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let first = writer
        .append(&[delta("a"), delta("b")])
        .expect("first batch");
    let second = writer.append(&[delta("c")]).expect("second batch");
    let before = log.read(Offset::new(1, 0), 1 << 20).expect("read before");
    // The process stops: the writer and the log are gone, the file keeps a
    // partial record.
    drop(writer);
    drop(log);
    let path = fixture.segment_path(1, &turn(1));
    append_raw(&path, br#"{"type":"text_delta","te"#);
    let complete = fs::read(&path).expect("segment").len() - 24;

    let log = fixture.open();

    let bytes = fs::read(&path).expect("segment");
    let mut expected = before.bytes.clone();
    expected.extend_from_slice(&interrupted());
    expected.push(b'\n');
    assert_eq!(
        bytes, expected,
        "the torn line is gone, one record is added"
    );
    assert_eq!(complete as u64, second.position);
    assert_eq!(log.tail(), Offset::new(1, bytes.len() as u64));
    let all = log.read(Offset::new(1, 0), 1 << 20).expect("read");
    let records = split(&all.bytes);
    assert_eq!(records[..3], [delta("a"), delta("b"), delta("c")]);
    assert_interrupted_record(&records[3]);
    // Offsets handed out before the stop still read the same records.
    let from_first = log.read(first, 1 << 20).expect("read from an old offset");
    assert_eq!(split(&from_first.bytes)[0], delta("c"));
    assert_eq!(
        log.read(second, 1 << 20).expect("read").records,
        1,
        "only the interrupted record follows the old tail"
    );
    // The recovered segment is ended; the next turn gets the next segment.
    let chunk = log.read_turn(&turn(1), 0, 1 << 20).expect("turn");
    assert!(chunk.ended);
    assert_eq!(log.begin_segment(&turn(2)).expect("next").segment(), 2);
}

#[test]
fn an_unended_segment_without_a_torn_line_gets_the_interrupted_record_only() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    writer.append(&[delta("a")]).expect("append");
    drop(writer);
    drop(log);

    let log = fixture.open();

    let all = log.read(Offset::new(1, 0), 1 << 20).expect("read");
    let records = split(&all.bytes);
    assert_eq!(records.len(), 2);
    assert_eq!(records[0], delta("a"));
    assert_interrupted_record(&records[1]);
}

#[test]
fn a_segment_created_but_never_written_ends_with_the_interrupted_record() {
    let fixture = Fixture::new();
    let log = fixture.open();
    drop(log.begin_segment(&turn(1)).expect("begin"));
    drop(log);

    let log = fixture.open();

    let all = log.read(Offset::new(1, 0), 1 << 20).expect("read");
    assert_eq!(all.records, 1);
    assert_interrupted_record(&split(&all.bytes)[0]);
}

#[test]
fn an_ended_newest_segment_is_left_unchanged_byte_for_byte() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let end = finished_turn(&log, 1, &[delta("a")]);
    drop(log);
    let path = fixture.segment_path(1, &turn(1));
    let ended = fs::read(&path).expect("segment");
    assert_eq!(ended.len() as u64, end.position);

    let log = fixture.open();
    assert_eq!(fs::read(&path).expect("segment"), ended);
    assert_eq!(log.tail(), end);

    // Bytes after the turn_end record are not read and not changed either.
    drop(log);
    append_raw(&path, b"{\"type\":\"te");
    let with_garbage = fs::read(&path).expect("segment");
    let log = fixture.open();
    assert_eq!(fs::read(&path).expect("segment"), with_garbage);
    assert_eq!(log.tail(), end);
    let all = log.read(Offset::new(1, 0), 1 << 20).expect("read");
    assert_eq!(all.bytes, ended);
}

#[test]
fn recovery_is_idempotent() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    writer.append(&[delta("a")]).expect("append");
    drop(writer);
    drop(log);
    fixture.open();
    let once = fs::read(fixture.segment_path(1, &turn(1))).expect("segment");

    fixture.open();

    assert_eq!(
        fs::read(fixture.segment_path(1, &turn(1))).expect("segment"),
        once
    );
}

#[test]
fn only_the_newest_segment_is_recovered() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut first = log.begin_segment(&turn(1)).expect("first");
    first.append(&[delta("a")]).expect("append");
    drop(first);
    let mut second = log.begin_segment(&turn(2)).expect("second");
    second.append(&[delta("b")]).expect("append");
    drop(second);
    drop(log);
    let older = fs::read(fixture.segment_path(1, &turn(1))).expect("segment");

    fixture.open();

    assert_eq!(
        fs::read(fixture.segment_path(1, &turn(1))).expect("segment"),
        older
    );
    assert_eq!(
        split(&fs::read(fixture.segment_path(2, &turn(2))).expect("segment")).len(),
        2
    );
}

#[test]
fn a_segment_still_held_by_a_writer_is_not_recovered_from_under_it() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let end = writer.append(&[delta("a")]).expect("append");

    let second = EventLog::open(&fixture.session, None, None);

    match second {
        Err(EventLogError::Io { source, .. }) => {
            assert_eq!(source.kind(), std::io::ErrorKind::WouldBlock)
        }
        other => panic!("expected the lock to refuse, got {other:?}"),
    }
    assert_eq!(
        fs::metadata(fixture.segment_path(1, &turn(1)))
            .expect("stat")
            .len(),
        end.position
    );
    assert_eq!(writer.state(), WriterState::Open);
}

#[test]
fn recovery_writes_only_while_the_authority_holds() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    writer.append(&[delta("a")]).expect("append");
    drop(writer);
    drop(log);
    append_raw(&fixture.segment_path(1, &turn(1)), b"{\"torn");
    let before = fs::read(fixture.segment_path(1, &turn(1))).expect("segment");
    let authority = Authority::granted();
    authority.revoke();

    let result = EventLog::open(&fixture.session, Some(authority.clone()), None);

    assert!(
        matches!(result, Err(EventLogError::Ownership(_))),
        "{result:?}"
    );
    assert_eq!(
        fs::read(fixture.segment_path(1, &turn(1))).expect("segment"),
        before
    );

    // An ended segment needs no write, so it opens without the authority.
    let ended = Fixture::new();
    finished_turn(&ended.open(), 1, &[delta("a")]);
    assert!(EventLog::open(&ended.session, Some(authority), None).is_ok());
}

#[test]
fn names_that_are_not_segments_are_ignored() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.events_dir()).expect("directory");
    let dir = fixture.events_dir();
    for name in [
        "notes.txt".to_string(),
        "restore.tmp-0011223344556677".to_string(),
        format!("0000000000000009.{}.jsonl", "A".repeat(32)),
        format!("000000000000009.{}.jsonl", "a".repeat(32)),
        format!("0000000000000000.{}.jsonl", "a".repeat(32)),
        format!("0000000000000009.{}.jsonl.tmp", "a".repeat(32)),
    ] {
        fs::write(dir.join(name), b"{\"x\":1}\n").expect("junk file");
    }

    let log = fixture.open();

    assert_eq!(log.tail(), Offset::new(1, 0));
    assert_eq!(log.begin_segment(&turn(1)).expect("begin").segment(), 1);
}

#[test]
fn a_symbolic_link_for_the_directory_or_a_segment_is_not_followed() {
    let outside = tempfile::tempdir().expect("outside");
    let target = outside
        .path()
        .join(format!("0000000000000001.{}.jsonl", turn(1)));
    fs::write(&target, b"{\"a\":1}\n").expect("target");

    // The event log directory is a link to a directory holding a segment.
    let linked_dir = Fixture::new();
    symlink(outside.path(), linked_dir.events_dir()).expect("link");
    assert!(EventLog::open(&linked_dir.session, None, None).is_err());

    // One segment is a link to a file outside.
    let linked_file = Fixture::new();
    fs::create_dir(linked_file.events_dir()).expect("directory");
    symlink(&target, linked_file.segment_path(1, &turn(1))).expect("link");
    assert!(EventLog::open(&linked_file.session, None, None).is_err());

    assert_eq!(
        fs::read(&target).expect("target"),
        b"{\"a\":1}\n",
        "untouched"
    );
    assert_eq!(fs::read_dir(outside.path()).expect("outside").count(), 1);
}

#[test]
fn two_segment_files_with_the_same_number_are_reported() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.events_dir()).expect("directory");
    for n in [1u8, 2] {
        fs::write(fixture.segment_path(1, &turn(n)), b"").expect("segment");
    }

    let result = EventLog::open(&fixture.session, None, None);

    assert!(
        matches!(result, Err(EventLogError::Corrupt(_))),
        "{result:?}"
    );
}
