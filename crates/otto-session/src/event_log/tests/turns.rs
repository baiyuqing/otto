use super::*;

fn numbered(n: usize) -> Vec<u8> {
    delta(&format!("r{n}"))
}

/// Appends `count` numbered records in batches of irregular sizes, so the
/// 256-record index boundary falls inside a batch.
fn append_numbered(writer: &mut SegmentWriter, count: usize) {
    let mut next = 0;
    for size in [1usize, 100, 150, 7].iter().cycle() {
        if next >= count {
            break;
        }
        let end = (next + size).min(count);
        let batch: Vec<Vec<u8>> = (next..end).map(numbered).collect();
        writer.append(&batch).expect("append");
        next = end;
    }
}

fn read_sequences(log: &EventLog, turn_id: &str, first: u64, max_bytes: usize) -> TurnChunk {
    log.read_turn(turn_id, first, max_bytes).expect("read_turn")
}

fn assert_numbered(chunk: &TurnChunk, first: usize) {
    let records = split(&chunk.bytes);
    assert_eq!(records.len() as u64, chunk.count);
    for (offset, record) in records.iter().enumerate() {
        assert_eq!(
            record,
            &numbered(first + offset),
            "sequence {}",
            first + offset
        );
    }
}

#[test]
fn a_turn_is_found_by_the_id_in_the_segment_file_name() {
    let fixture = Fixture::new();
    let log = fixture.open();
    finished_turn(&log, 1, &[delta("a")]);
    finished_turn(&log, 2, &[delta("b")]);

    assert_eq!(log.turn_segment(&turn(1)), Some(1));
    assert_eq!(log.turn_segment(&turn(2)), Some(2));
    assert_eq!(log.turn_segment(&turn(3)), None);
    assert_eq!(log.turn_segment("not a turn id"), None);
    assert_eq!(log.turn_segment(&"../".repeat(11)), None);
    assert!(matches!(
        log.read_turn(&turn(3), 0, 64),
        Err(ReadError::NotFound)
    ));
    assert!(matches!(
        log.read_turn("../etc/passwd", 0, 64),
        Err(ReadError::NotFound)
    ));
}

#[test]
fn sequence_numbers_count_records_from_zero_including_beyond_the_first_256() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    append_numbered(&mut writer, 700);

    for first in [0usize, 1, 255, 256, 257, 300, 511, 512, 513, 699] {
        let chunk = read_sequences(&log, &turn(1), first as u64, 1 << 24);
        assert_eq!(chunk.first_sequence, first as u64);
        assert_eq!(chunk.count, (700 - first) as u64, "from {first}");
        assert_numbered(&chunk, first);
        assert!(chunk.at_end);
        assert!(!chunk.ended, "the writer has not ended the segment");
    }
}

#[test]
fn a_first_sequence_past_the_last_record_returns_no_records() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    append_numbered(&mut writer, 300);

    for first in [300u64, 301, 100_000] {
        let chunk = read_sequences(&log, &turn(1), first, 1 << 20);
        assert_eq!(
            (chunk.count, chunk.at_end, chunk.first_sequence),
            (0, true, first)
        );
        assert!(chunk.bytes.is_empty());
    }
}

#[test]
fn paging_by_sequence_returns_whole_records_and_resumes_at_the_next_sequence() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    append_numbered(&mut writer, 600);
    writer.append(&[turn_end("ok")]).expect("end");

    let mut next = 0u64;
    let mut seen = 0usize;
    loop {
        let chunk = read_sequences(&log, &turn(1), next, 700);
        assert_eq!(chunk.first_sequence, next);
        assert!(chunk.ended);
        if chunk.count > 1 {
            assert!(chunk.bytes.len() <= 700);
        }
        let records = split(&chunk.bytes);
        let numbered_count = records
            .iter()
            .filter(|r| r.starts_with(b"{\"type\":\"text_delta\""))
            .count();
        for (index, record) in records.iter().take(numbered_count).enumerate() {
            assert_eq!(record, &numbered(next as usize + index));
        }
        seen += records.len();
        next += chunk.count;
        if chunk.at_end {
            break;
        }
        assert!(chunk.count > 0, "no progress");
    }
    assert_eq!(seen, 601);
    assert_eq!(next, 601);
}

#[test]
fn the_ended_flag_follows_turn_end_and_later_segments() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut first = log.begin_segment(&turn(1)).expect("first");
    first.append(&[delta("a")]).expect("append");
    assert!(!read_sequences(&log, &turn(1), 0, 1 << 20).ended);
    drop(first);
    // A failed or dropped writer's segment is ended once a later one exists.
    assert!(!read_sequences(&log, &turn(1), 0, 1 << 20).ended);
    let mut second = log.begin_segment(&turn(2)).expect("second");
    assert!(read_sequences(&log, &turn(1), 0, 1 << 20).ended);
    assert!(!read_sequences(&log, &turn(2), 0, 1 << 20).ended);
    second.append(&[turn_end("ok")]).expect("end");
    assert!(read_sequences(&log, &turn(2), 0, 1 << 20).ended);
}

#[test]
fn a_segment_not_written_by_this_process_gets_the_same_answers_from_a_scan() {
    let fixture = Fixture::new();
    let written = fixture.open();
    let mut writer = written.begin_segment(&turn(1)).expect("begin");
    append_numbered(&mut writer, 1000);
    writer.append(&[turn_end("ok")]).expect("end");
    let reopened = fixture.open();

    for first in (0..1002u64)
        .step_by(37)
        .chain([255, 256, 511, 512, 767, 768, 1000, 1001])
    {
        let by_writer = written.read_turn(&turn(1), first, 4096).expect("written");
        let by_scan = reopened.read_turn(&turn(1), first, 4096).expect("scanned");
        assert_eq!(by_scan, by_writer, "first sequence {first}");
    }
    // 1000 numbered records and the turn_end record: sequences 0..=1000.
    let tail = reopened.read_turn(&turn(1), 999, 1 << 20).expect("tail");
    assert_eq!(tail.count, 2);
    assert!(tail.ended && tail.at_end);
}

#[test]
fn a_recovered_segment_is_indexed_including_the_interrupted_record() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    append_numbered(&mut writer, 300);
    drop(writer);
    drop(log);

    let log = fixture.open();

    let chunk = read_sequences(&log, &turn(1), 299, 1 << 20);
    assert_eq!(chunk.count, 2);
    assert!(chunk.ended);
    assert_eq!(split(&chunk.bytes)[0], numbered(299));
}
