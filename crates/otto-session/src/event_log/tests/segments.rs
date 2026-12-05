use super::*;

fn first_segment_end(log: &EventLog) -> Offset {
    log.segment_end(1).expect("segment 1").end
}

#[test]
fn a_read_stays_in_its_segment_at_the_end_of_an_ended_one() {
    let fixture = Fixture::new();
    let log = fixture.open();
    finished_turn(&log, 1, &[delta("a")]);
    finished_turn(&log, 2, &[delta("b")]);

    let first = log
        .read_segment(1, Offset::new(1, 0), 1 << 20)
        .expect("read segment 1");
    assert_eq!(split(&first.bytes), [delta("a"), turn_end("ok")]);
    assert_eq!(first.next, first_segment_end(&log));
    assert!(first.at_end && first.ended);

    // `read` continues in segment 2 here; `read_segment` does not.
    let at_end = log
        .read_segment(1, first.next, 1 << 20)
        .expect("read at the end");
    assert_eq!(at_end.records, 0);
    assert_eq!(at_end.next, first.next);
    assert!(at_end.at_end && at_end.ended);
    assert_eq!(log.read(first.next, 1 << 20).expect("read").next.segment, 2);
}

#[test]
fn ended_follows_turn_end_or_a_later_segment() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    assert_eq!(
        log.segment_end(1),
        Some(SegmentEnd {
            end: Offset::new(1, 0),
            ended: false
        })
    );
    writer.append(&[delta("a")]).expect("append");
    let open = log
        .read_segment(1, Offset::new(1, 0), 1 << 20)
        .expect("read");
    assert!(open.at_end && !open.ended);
    assert!(!log.segment_end(1).expect("segment").ended);

    writer.append(&[turn_end("ok")]).expect("append end");
    assert!(log.segment_end(1).expect("segment").ended);
    let closed = log.read_segment(1, open.next, 1 << 20).expect("read");
    assert!(closed.at_end && closed.ended);
    assert_eq!(closed.records, 1);
}

#[test]
fn an_abandoned_segment_is_ended_once_a_later_segment_exists() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    writer.append(&[delta("a")]).expect("append");
    drop(writer);
    // The writer was dropped before `turn_end`.
    assert!(!log.segment_end(1).expect("segment").ended);

    let _next = log.begin_segment(&turn(2)).expect("begin the next turn");
    assert!(log.segment_end(1).expect("segment").ended);
    assert!(!log.segment_end(2).expect("segment").ended);
    let chunk = log
        .read_segment(1, Offset::new(1, 0), 1 << 20)
        .expect("read");
    assert!(chunk.at_end && chunk.ended);
}

#[test]
fn at_end_is_true_only_on_the_read_that_reaches_the_end() {
    let fixture = Fixture::new();
    let log = fixture.open();
    finished_turn(&log, 1, &[delta("a"), delta("b"), delta("c")]);

    let (mut at, mut seen) = (Offset::new(1, 0), Vec::new());
    loop {
        let chunk = log.read_segment(1, at, 1).expect("read");
        assert_eq!(chunk.records, 1, "one record per read with a 1-byte limit");
        seen.push(chunk.at_end);
        at = chunk.next;
        if chunk.at_end {
            break;
        }
    }
    assert_eq!(seen, [false, false, false, true]);
    assert_eq!(at, first_segment_end(&log));
}

#[test]
fn an_offset_that_is_not_a_position_of_the_segment_is_invalid() {
    let fixture = Fixture::new();
    let log = fixture.open();
    finished_turn(&log, 1, &[delta("a")]);
    finished_turn(&log, 2, &[delta("b")]);
    let end = first_segment_end(&log);

    for from in [
        Offset::new(2, 0),
        Offset::new(1, 1),
        Offset::new(1, end.position + 1),
    ] {
        assert!(
            matches!(log.read_segment(1, from, 64), Err(ReadError::Invalid)),
            "{from}"
        );
    }
}

#[test]
fn a_segment_that_is_not_retained_is_not_found() {
    let fixture = Fixture::new();
    let log = fixture.open();
    finished_turn(&log, 1, &[delta("a")]);
    assert!(matches!(
        log.read_segment(7, Offset::new(7, 0), 64),
        Err(ReadError::NotFound)
    ));
    assert_eq!(log.segment_end(7), None);

    // Deleted after the table lookup: the file is gone, the table still has it.
    fs::remove_file(fixture.segment_path(1, &turn(1))).expect("delete segment");
    assert!(matches!(
        log.read_segment(1, Offset::new(1, 0), 64),
        Err(ReadError::NotFound)
    ));

    // Deleted by retention: the table no longer has it.
    let aged = Fixture::new();
    let first = aged.open();
    finished_turn(&first, 1, &[delta("a")]);
    finished_turn(&first, 2, &[delta("b")]);
    age(&aged.segment_path(1, &turn(1)), 2 * 24 * 3600);
    drop(first);
    // Retention runs when a segment begins and never deletes the newest
    // segment, which is segment 2 here.
    let retained =
        EventLog::open(&aged.session, None, Some(Duration::from_secs(3600))).expect("open");
    let _writer = retained.begin_segment(&turn(3)).expect("begin");
    assert_eq!(retained.segment_end(1), None);
    assert!(matches!(
        retained.read_segment(1, Offset::new(1, 0), 64),
        Err(ReadError::NotFound)
    ));
}
