use super::*;

/// Segment 1 is ended with three records; segment 2 is being written.
fn log_with_two_segments(fixture: &Fixture) -> (EventLog, SegmentWriter, Offset, Offset) {
    let log = fixture.open();
    let end_of_first = finished_turn(&log, 1, &[delta("one"), delta("two")]);
    let mut writer = log.begin_segment(&turn(2)).expect("second segment");
    let tail = writer.append(&[delta("x")]).expect("append");
    (log, writer, end_of_first, tail)
}

#[test]
fn a_position_inside_a_record_is_invalid() {
    let fixture = Fixture::new();
    let (log, _writer, _, _) = log_with_two_segments(&fixture);

    for position in [1, 3, 20] {
        assert!(
            matches!(
                log.read(Offset::new(1, position), 64),
                Err(ReadError::Invalid)
            ),
            "segment 1 position {position}"
        );
        assert!(
            matches!(
                log.read(Offset::new(2, position), 64),
                Err(ReadError::Invalid)
            ),
            "segment 2 position {position}"
        );
    }
}

#[test]
fn record_boundaries_and_position_zero_are_valid() {
    let fixture = Fixture::new();
    let (log, _writer, end_of_first, _) = log_with_two_segments(&fixture);

    let after_one = delta("one").len() as u64 + 1;
    let chunk = log
        .read(Offset::new(1, after_one), 1 << 20)
        .expect("boundary");
    assert_eq!(split(&chunk.bytes)[0], delta("two"));
    assert!(log.read(Offset::new(2, 0), 64).is_ok());
    assert!(
        log.read(end_of_first, 64).is_ok(),
        "end of an ended segment"
    );
}

#[test]
fn a_position_beyond_the_durable_end_is_invalid() {
    let fixture = Fixture::new();
    let (log, _writer, end_of_first, tail) = log_with_two_segments(&fixture);

    for beyond in [
        Offset::new(2, tail.position + 1),
        Offset::new(2, tail.position + 4096),
        Offset::new(1, end_of_first.position + 1),
    ] {
        assert!(
            matches!(log.read(beyond, 64), Err(ReadError::Invalid)),
            "{beyond}"
        );
    }
}

#[test]
fn a_segment_above_the_newest_is_invalid_and_below_the_oldest_is_expired() {
    let fixture = Fixture::new();
    let (log, _writer, _, _) = log_with_two_segments(&fixture);

    for above in [Offset::new(3, 0), Offset::new(40, 0)] {
        assert!(
            matches!(log.read(above, 64), Err(ReadError::Invalid)),
            "{above}"
        );
    }
    assert!(matches!(
        log.read(Offset::new(0, 0), 64),
        Err(ReadError::Expired)
    ));
}

#[test]
fn bytes_written_after_a_snapshot_are_not_part_of_an_earlier_read() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let tail = writer.append(&[delta("a")]).expect("append");
    let before = log.read(Offset::new(1, 0), 1 << 20).expect("read");
    writer.append(&[delta("b")]).expect("append more");

    assert_eq!(before.next, tail);
    assert_eq!(split(&before.bytes), [delta("a")]);
}
