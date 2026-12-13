use super::*;

#[test]
fn an_empty_log_has_one_valid_offset_and_creates_nothing() {
    let fixture = Fixture::new();
    let log = fixture.open();

    assert_eq!(log.tail(), Offset::new(1, 0));
    assert_eq!(log.oldest(), Offset::new(1, 0));
    assert_eq!(
        log.read(Offset::new(1, 0), 1024).expect("read at start"),
        ReadChunk {
            bytes: Vec::new(),
            records: 0,
            next: Offset::new(1, 0),
            up_to_date: true,
        }
    );
    assert!(matches!(
        log.read(Offset::new(1, 1), 1024),
        Err(ReadError::Invalid)
    ));
    assert!(matches!(
        log.read(Offset::new(2, 0), 1024),
        Err(ReadError::Invalid)
    ));
    assert!(matches!(
        log.read(Offset::new(0, 0), 1024),
        Err(ReadError::Expired)
    ));
    assert!(
        !fixture.events_dir().exists(),
        "opening an empty log creates no directory"
    );
}

#[test]
fn a_log_without_a_directory_answers_per_segment_reads_as_empty_and_reads_the_first_segment() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let first = turn(1);

    assert!(log.segment_end(1).is_none());
    assert_eq!(log.turn_segment(&first), None);
    assert!(matches!(
        log.read_segment(1, Offset::new(1, 0), 1024),
        Err(ReadError::NotFound)
    ));
    assert!(matches!(
        log.read_turn(&first, 0, 1024),
        Err(ReadError::NotFound)
    ));

    let mut writer = log.begin_segment(&first).expect("begin");
    let end = writer.append(&[delta("a")]).expect("append");
    assert!(fixture.events_dir().is_dir(), "begin creates the directory");
    assert_eq!(log.turn_segment(&first), Some(1));
    assert_eq!(log.segment_end(1).expect("segment").end, end);
    let chunk = log
        .read_segment(1, Offset::new(1, 0), 1024)
        .expect("read segment");
    assert_eq!(split(&chunk.bytes), vec![delta("a")]);
    let turn_chunk = log.read_turn(&first, 0, 1024).expect("read turn");
    assert_eq!(turn_chunk.count, 1);
    assert_eq!(log.read(Offset::new(1, 0), 1024).expect("read").records, 1);
}

#[test]
fn open_succeeds_when_the_session_directory_is_missing_and_begin_reports_it() {
    let fixture = Fixture::new();
    let session = fixture.dir.path().join("missing").join("s.jsonl");
    let log = EventLog::open(&session, None, None).expect("open");
    assert_eq!(log.tail(), Offset::new(1, 0));

    for _ in 0..2 {
        // The failed start releases the writer slot, so the second attempt
        // fails the same way instead of with `WriterActive`.
        match log.begin_segment(&turn(1)) {
            Err(EventLogError::Io { source, .. }) => {
                assert_eq!(source.kind(), std::io::ErrorKind::NotFound)
            }
            other => panic!("expected an I/O error, got {other:?}"),
        }
    }
}

#[test]
fn appended_records_are_read_back_and_offsets_name_record_boundaries() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let log = fixture.open();

    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    assert_eq!(writer.segment(), 1);
    let first = writer
        .append(&[delta("a"), delta("bb")])
        .expect("first batch");
    let second = writer.append(&[delta("ccc")]).expect("second batch");

    let first_len = framed(&[delta("a"), delta("bb")]).len() as u64;
    assert_eq!(first, Offset::new(1, first_len));
    assert_eq!(
        second.position,
        first_len + framed(&[delta("ccc")]).len() as u64
    );
    assert_eq!(log.tail(), second);

    let all = log.read(Offset::new(1, 0), 1 << 20).expect("read all");
    assert_eq!(all.records, 3);
    assert_eq!(split(&all.bytes), [delta("a"), delta("bb"), delta("ccc")]);
    assert_eq!(all.next, second);
    assert!(all.up_to_date);

    // The offset a batch returned resumes after exactly that batch.
    let rest = log.read(first, 1 << 20).expect("read rest");
    assert_eq!(split(&rest.bytes), [delta("ccc")]);

    let path = fixture.segment_path(1, &turn(1));
    assert_eq!(fs::read(&path).expect("segment"), all.bytes);
    let mode = |path: &Path| fs::metadata(path).expect("stat").permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600, "segment mode");
    assert_eq!(mode(&fixture.events_dir()), 0o700, "directory mode");
}

#[test]
fn max_bytes_pages_return_whole_records_and_resume_exactly() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let records: Vec<Vec<u8>> = [5usize, 50, 3, 200, 7, 7, 120, 1]
        .iter()
        .enumerate()
        .map(|(index, size)| delta(&format!("{index}{}", "x".repeat(*size))))
        .collect();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    writer.append(&records).expect("append");

    let chunks = read_to_tail(&log, Offset::new(1, 0), 100);

    let mut at = Offset::new(1, 0);
    let mut joined = Vec::new();
    for chunk in &chunks {
        assert!(chunk.bytes.ends_with(b"\n"), "a chunk ends at a record end");
        if chunk.records > 1 {
            assert!(chunk.bytes.len() <= 100, "{} bytes", chunk.bytes.len());
        }
        let advanced = at.position + chunk.bytes.len() as u64;
        assert_eq!(chunk.next, Offset::new(1, advanced), "next resumes exactly");
        at = chunk.next;
        joined.extend_from_slice(&chunk.bytes);
    }
    assert_eq!(joined, framed(&records));
    let oversized = chunks
        .iter()
        .find(|chunk| chunk.bytes.len() > 100)
        .expect("a record over max_bytes is still returned");
    assert_eq!(
        oversized.records, 1,
        "an oversized record is returned alone"
    );
    assert!(chunks.last().expect("chunks").up_to_date);
    assert!(!chunks[0].up_to_date);
}

#[test]
fn a_read_at_the_end_of_an_ended_segment_continues_in_the_next() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let end_of_first = finished_turn(&log, 1, &[delta("1a"), delta("1b")]);
    finished_turn(&log, 2, &[delta("2a")]);
    let mut open = log.begin_segment(&turn(3)).expect("third segment");
    open.append(&[delta("3a")]).expect("append");
    let tail = log.tail();
    assert_eq!(tail.segment, 3);
    assert_eq!(log.oldest(), Offset::new(1, 0));

    // One chunk per segment; the chunk that ends a segment names the next.
    let first = log.read(Offset::new(1, 0), 1 << 20).expect("first");
    assert_eq!(
        split(&first.bytes),
        [delta("1a"), delta("1b"), turn_end("ok")]
    );
    assert_eq!(first.next, Offset::new(2, 0));
    assert!(!first.up_to_date);
    let second = log.read(first.next, 1 << 20).expect("second");
    assert_eq!(split(&second.bytes), [delta("2a"), turn_end("ok")]);
    assert_eq!(second.next, Offset::new(3, 0));
    let third = log.read(second.next, 1 << 20).expect("third");
    assert_eq!(split(&third.bytes), [delta("3a")]);
    assert_eq!(third.next, tail);
    assert!(third.up_to_date);
    let at_tail = log.read(tail, 1 << 20).expect("tail");
    assert_eq!((at_tail.records, at_tail.next), (0, tail));

    // The end of segment 1 and position 0 of segment 2 name the same point.
    assert_eq!(end_of_first.segment, 1);
    let from_end = log.read(end_of_first, 1 << 20).expect("from the end");
    assert_eq!(from_end, second);

    // One record per read still visits all six records in order.
    let singles = read_to_tail(&log, Offset::new(1, 0), 1);
    let seen: Vec<_> = singles
        .iter()
        .flat_map(|chunk| split(&chunk.bytes))
        .collect();
    assert_eq!(
        seen,
        [
            delta("1a"),
            delta("1b"),
            turn_end("ok"),
            delta("2a"),
            turn_end("ok"),
            delta("3a")
        ]
    );
    assert!(singles.iter().all(|chunk| chunk.records == 1));

    // An offset taken at the tail sees only what is appended afterwards.
    open.append(&[delta("3b")]).expect("append more");
    let new = log.read(tail, 1 << 20).expect("new records");
    assert_eq!(split(&new.bytes), [delta("3b")]);
    assert_eq!(new.next, log.tail());
}

#[test]
fn a_new_empty_segment_is_a_continuation_point_with_no_records() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let end_of_first = finished_turn(&log, 1, &[delta("a")]);
    let _writer = log.begin_segment(&turn(2)).expect("second segment");

    assert_eq!(log.tail(), Offset::new(2, 0));
    let chunk = log.read(end_of_first, 1024).expect("read at the old end");
    assert_eq!(
        chunk,
        ReadChunk {
            bytes: Vec::new(),
            records: 0,
            next: Offset::new(2, 0),
            up_to_date: true,
        }
    );
    // Reading the first segment ends at its end and names the empty segment.
    let first = log.read(Offset::new(1, 0), 1024).expect("first");
    assert_eq!(first.next, Offset::new(2, 0));
    assert!(first.up_to_date);
}
