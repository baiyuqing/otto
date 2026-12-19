//! Size limits at their exact boundaries: one record of
//! [`MAX_RECORD_BYTES`], a segment of [`MAX_SEGMENT_BYTES`], a batch that
//! fills a lowered segment limit, and a read that fills `max_bytes`.

use std::io::{Seek, SeekFrom, Write};

use super::*;

/// A `turn_end` record padded with a `pad` field to exactly `len` bytes.
fn turn_end_of_len(len: usize) -> Vec<u8> {
    let base = br#"{"type":"turn_end","status":"ok","pad":""}"#.len();
    let record = format!(
        r#"{{"type":"turn_end","status":"ok","pad":"{}"}}"#,
        "x".repeat(len - base)
    );
    assert_eq!(record.len(), len);
    record.into_bytes()
}

/// A `text_delta` record of exactly `len` bytes.
fn delta_of_len(len: usize) -> Vec<u8> {
    let base = delta("").len();
    let record = delta(&"y".repeat(len - base));
    assert_eq!(record.len(), len);
    record
}

/// Writes `bytes` as segment `segment` of `turn_id`, creating the directory.
fn write_segment(fixture: &Fixture, segment: u64, turn_id: &str, bytes: &[u8]) -> PathBuf {
    fs::create_dir_all(fixture.events_dir()).expect("events dir");
    let path = fixture.segment_path(segment, turn_id);
    fs::write(&path, bytes).expect("write segment");
    path
}

fn interrupted() -> Vec<u8> {
    let mut record = serde_json::to_vec(&otto_events::WireEvent::turn_end(
        otto_events::TURN_END_INTERRUPTED,
        "",
    ))
    .expect("encode");
    record.push(b'\n');
    record
}

#[test]
fn a_turn_end_record_of_exactly_the_record_limit_is_written_read_and_kept() {
    let fixture = Fixture::new();
    let record = turn_end_of_len(MAX_RECORD_BYTES);
    {
        let log = fixture.open();
        let mut writer = log.begin_segment(&turn(1)).expect("begin");
        writer
            .append(std::slice::from_ref(&record))
            .expect("a record of exactly the limit is accepted");
        assert_eq!(writer.state(), WriterState::Ended);
    }
    let path = fixture.segment_path(1, &turn(1));
    let written = fs::read(&path).expect("segment");

    let log = fixture.open();

    assert_eq!(
        fs::read(&path).expect("segment"),
        written,
        "the last record is a turn_end, so recovery adds nothing"
    );
    let chunk = log.read(Offset::new(1, 0), usize::MAX).expect("read");
    assert_eq!(chunk.records, 1);
    assert_eq!(split(&chunk.bytes), [record]);
}

#[test]
fn a_last_turn_end_over_the_record_limit_is_not_trusted_and_gets_an_interrupted_record() {
    let fixture = Fixture::new();
    let mut bytes = turn_end_of_len(MAX_RECORD_BYTES + 1);
    bytes.push(b'\n');
    let path = write_segment(&fixture, 1, &turn(1), &bytes);

    let _log = fixture.open();

    let mut expected = bytes;
    expected.extend_from_slice(&interrupted());
    assert_eq!(fs::read(&path).expect("segment"), expected);
}

#[test]
fn a_read_reports_a_record_over_the_limit_after_a_small_one() {
    let fixture = Fixture::new();
    let mut bytes = framed(&[b"{}".to_vec(), delta_of_len(MAX_RECORD_BYTES + 100)]);
    bytes.extend_from_slice(&framed(&[turn_end("ok")]));
    write_segment(&fixture, 1, &turn(1), &bytes);
    let log = fixture.open();

    match log.read(Offset::new(1, 0), usize::MAX) {
        Err(ReadError::Io { op, source }) => {
            assert_eq!(op, "read segment");
            assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
            assert_eq!(source.to_string(), "a record is over the size limit");
        }
        other => panic!("expected the size error, got {other:?}"),
    }
}

#[test]
fn one_read_returns_many_small_records_totalling_more_than_the_record_limit() {
    let fixture = Fixture::new();
    // 9 MiB of 1 KiB records: more than the record limit in one chunk.
    let records: Vec<Vec<u8>> = (0..9 * 1024).map(|_| delta_of_len(1023)).collect();
    let mut bytes = framed(&records);
    bytes.extend_from_slice(&framed(&[turn_end("ok")]));
    write_segment(&fixture, 1, &turn(1), &bytes);
    let log = fixture.open();

    let chunk = log.read(Offset::new(1, 0), usize::MAX).expect("read");

    assert_eq!(chunk.records, 9 * 1024 + 1);
    assert_eq!(chunk.bytes, bytes);
}

#[test]
fn a_read_whose_records_fill_max_bytes_exactly_returns_all_of_them() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let records = [delta("first"), delta("second")];
    finished_turn(&log, 1, &records);
    let max_bytes = framed(&records).len();

    let chunk = log.read(Offset::new(1, 0), max_bytes).expect("read");

    assert_eq!(chunk.records, 2);
    assert_eq!(chunk.bytes, framed(&records));
}

#[test]
fn a_partial_tail_longer_than_the_interrupted_record_is_truncated_before_it() {
    let fixture = Fixture::new();
    let complete = framed(&[delta("kept")]);
    let mut bytes = complete.clone();
    bytes.extend_from_slice(
        format!(r#"{{"type":"text_delta","text":"{}"#, "z".repeat(200)).as_bytes(),
    );
    let path = write_segment(&fixture, 1, &turn(1), &bytes);

    let _log = fixture.open();

    let mut expected = complete;
    expected.extend_from_slice(&interrupted());
    assert_eq!(fs::read(&path).expect("segment"), expected);
}

/// Writes a sparse segment of `len` bytes whose last record is a `turn_end`.
fn sparse_segment(fixture: &Fixture, segment: u64, turn_id: &str, len: u64) -> PathBuf {
    let path = write_segment(fixture, segment, turn_id, b"");
    let mut tail = b"\n".to_vec();
    tail.extend_from_slice(&framed(&[turn_end("ok")]));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open");
    file.set_len(len).expect("set length");
    file.seek(SeekFrom::Start(len - tail.len() as u64))
        .expect("seek");
    file.write_all(&tail).expect("write tail");
    path
}

#[test]
fn a_newest_segment_of_exactly_the_segment_limit_opens() {
    let fixture = Fixture::new();
    let path = sparse_segment(&fixture, 1, &turn(1), MAX_SEGMENT_BYTES);

    let log = fixture.open();

    assert_eq!(log.tail(), Offset::new(1, MAX_SEGMENT_BYTES));
    assert_eq!(
        fs::metadata(&path).expect("segment").len(),
        MAX_SEGMENT_BYTES
    );
}

#[test]
fn an_older_segment_over_the_segment_limit_fails_the_open() {
    let fixture = Fixture::new();
    sparse_segment(&fixture, 1, &turn(1), MAX_SEGMENT_BYTES + 1);
    write_segment(&fixture, 2, &turn(2), &framed(&[turn_end("ok")]));

    match EventLog::open(&fixture.session, None, None) {
        Err(EventLogError::Corrupt(message)) => {
            assert_eq!(message, "a segment is over the size limit")
        }
        other => panic!("expected the size error, got {other:?}"),
    }
}

fn limited_to_100_bytes(fixture: &Fixture) -> EventLog {
    EventLog::open_limited(
        std::sync::Arc::new(otto_fs::PosixDriver),
        &fixture.session,
        None,
        None,
        100,
    )
    .expect("open")
}

#[test]
fn the_first_batch_counts_each_record_newline_against_the_segment_limit() {
    let fixture = Fixture::new();
    let log = limited_to_100_bytes(&fixture);
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    // 100 bytes and a newline: one byte over the limit.
    let result = writer.append(&[delta_of_len(100)]);
    assert!(
        matches!(result, Err(EventLogError::SegmentFull)),
        "{result:?}"
    );
    assert_eq!(log.tail(), Offset::new(1, 0));

    let fixture = Fixture::new();
    let log = limited_to_100_bytes(&fixture);
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let end = writer
        .append(&[delta_of_len(99)])
        .expect("99 bytes and a newline fill the limit");
    assert_eq!(end, Offset::new(1, 100));
}
