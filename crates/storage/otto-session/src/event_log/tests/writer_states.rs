use super::*;

fn file_len(fixture: &Fixture, segment: u64, turn_id: &str) -> u64 {
    fs::metadata(fixture.segment_path(segment, turn_id))
        .expect("segment")
        .len()
}

#[test]
fn a_second_open_writer_is_rejected_until_the_first_ends_fails_or_is_dropped() {
    let fixture = Fixture::new();
    let log = fixture.open();

    // Dropped while open.
    let first = log.begin_segment(&turn(1)).expect("first");
    assert!(matches!(
        log.begin_segment(&turn(2)),
        Err(EventLogError::WriterActive)
    ));
    drop(first);

    // Ended by turn_end.
    let mut second = log.begin_segment(&turn(2)).expect("second");
    assert_eq!(second.segment(), 2);
    assert!(matches!(
        log.begin_segment(&turn(3)),
        Err(EventLogError::WriterActive)
    ));
    second.append(&[turn_end("ok")]).expect("end");
    assert_eq!(second.state(), WriterState::Ended);

    // Failed while the writer value is still alive.
    let mut third = log.begin_segment(&turn(3)).expect("third");
    assert!(third.append(&[b"bad\nrecord".to_vec()]).is_err());
    assert_eq!(third.state(), WriterState::Failed);
    let fourth = log.begin_segment(&turn(4)).expect("fourth");
    assert_eq!(fourth.segment(), 4);
    drop((second, third));
}

#[test]
fn append_after_turn_end_is_rejected_and_writes_nothing() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let end = writer.append(&[delta("a"), turn_end("ok")]).expect("end");
    assert_eq!(writer.state(), WriterState::Ended);
    let bytes = fs::read(fixture.segment_path(1, &turn(1))).expect("segment");

    assert!(matches!(
        writer.append(&[delta("late")]),
        Err(EventLogError::WriterEnded)
    ));

    assert_eq!(
        fs::read(fixture.segment_path(1, &turn(1))).expect("segment"),
        bytes
    );
    assert_eq!(log.tail(), end);
}

#[test]
fn a_turn_end_that_is_not_the_last_record_of_a_batch_is_rejected() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");

    let result = writer.append(&[turn_end("ok"), delta("after")]);

    assert!(matches!(result, Err(EventLogError::InvalidRecord(_))));
    assert_eq!(writer.state(), WriterState::Failed);
    assert_eq!(file_len(&fixture, 1, &turn(1)), 0);
}

#[test]
fn a_text_delta_that_mentions_turn_end_does_not_end_the_segment() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let mut writer = log.begin_segment(&turn(1)).expect("begin");

    writer
        .append(&[br#"{"type":"text_delta","text":"turn_end"}"#.to_vec()])
        .expect("append");

    assert_eq!(writer.state(), WriterState::Open);
    writer.append(&[delta("more")]).expect("still open");
}

#[test]
fn invalid_records_are_rejected_before_anything_is_written() {
    let oversized = vec![b'x'; MAX_RECORD_BYTES + 1];
    let cases: Vec<(&str, Vec<Vec<u8>>)> = vec![
        (
            "embedded newline",
            vec![delta("a"), b"{\"a\":\n1}".to_vec()],
        ),
        ("empty record", vec![delta("a"), Vec::new()]),
        ("oversized record", vec![oversized]),
    ];
    for (label, records) in cases {
        let fixture = Fixture::new();
        let log = fixture.open();
        let mut writer = log.begin_segment(&turn(1)).expect("begin");

        let result = writer.append(&records);

        assert!(
            matches!(result, Err(EventLogError::InvalidRecord(_))),
            "{label}: {result:?}"
        );
        assert_eq!(writer.state(), WriterState::Failed, "{label}");
        assert_eq!(
            file_len(&fixture, 1, &turn(1)),
            0,
            "{label}: nothing written"
        );
        assert_eq!(log.tail(), Offset::new(1, 0), "{label}");
    }
}

#[test]
fn a_batch_past_the_segment_limit_is_rejected_and_the_durable_end_stays() {
    let fixture = Fixture::new();
    let log = EventLog::open_limited(
        std::sync::Arc::new(otto_platform::fsops::PosixDriver),
        &fixture.session,
        None,
        None,
        100,
    )
    .expect("open");
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    // 35 bytes with the newline: two fit in 100 bytes, three do not.
    let record = delta("abc");
    assert_eq!(record.len() + 1, 35);
    let end = writer
        .append(&[record.clone(), record.clone()])
        .expect("two fit");

    let result = writer.append(std::slice::from_ref(&record));

    assert!(
        matches!(result, Err(EventLogError::SegmentFull)),
        "{result:?}"
    );
    assert_eq!(writer.state(), WriterState::Failed);
    assert_eq!(log.tail(), end);
    assert_eq!(file_len(&fixture, 1, &turn(1)), end.position);
}

#[test]
fn a_segment_filled_exactly_to_the_limit_is_accepted() {
    let fixture = Fixture::new();
    let log = EventLog::open_limited(
        std::sync::Arc::new(otto_platform::fsops::PosixDriver),
        &fixture.session,
        None,
        None,
        70,
    )
    .expect("open");
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let record = delta("abc");

    writer
        .append(&[record.clone(), record])
        .expect("exactly 70 bytes");

    assert_eq!(writer.state(), WriterState::Open);
}

#[test]
fn a_revoked_authority_stops_the_write_before_any_byte_is_written() {
    let fixture = Fixture::new();
    let authority = Authority::granted();
    let log = EventLog::open(&fixture.session, Some(authority.clone()), None).expect("open");
    let mut writer = log.begin_segment(&turn(1)).expect("begin");
    let end = writer.append(&[delta("a")]).expect("granted");

    authority.revoke();
    let result = writer.append(&[delta("b")]);

    assert!(
        matches!(result, Err(EventLogError::Ownership(_))),
        "{result:?}"
    );
    assert_eq!(writer.state(), WriterState::Failed);
    assert_eq!(file_len(&fixture, 1, &turn(1)), end.position);
    assert_eq!(log.tail(), end);
}

#[test]
fn only_a_32_character_lowercase_hexadecimal_turn_id_names_a_segment() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let bad = [
        String::new(),
        "a".repeat(31),
        "a".repeat(33),
        "A".repeat(32),
        format!("{}/", "a".repeat(31)),
        format!("../{}", "a".repeat(29)),
        format!("{}.jsonl", "a".repeat(26)),
        "g".repeat(32),
        format!("{}\u{e9}", "a".repeat(30)),
    ];
    for id in bad {
        assert!(
            matches!(log.begin_segment(&id), Err(EventLogError::InvalidTurnId)),
            "{id:?}"
        );
    }
    assert!(
        !fixture.events_dir().exists(),
        "a rejected id creates nothing"
    );
    assert!(log.begin_segment(&turn(1)).is_ok(), "the slot is not taken");
}

#[test]
fn a_turn_id_that_already_has_a_segment_is_rejected_and_the_slot_stays_free() {
    let fixture = Fixture::new();
    let log = fixture.open();
    finished_turn(&log, 1, &[delta("a")]);

    let again = log.begin_segment(&turn(1));

    assert!(
        matches!(again, Err(EventLogError::DuplicateTurn)),
        "{again:?}"
    );
    assert!(
        !fixture.segment_path(2, &turn(1)).exists(),
        "no second segment was created for the turn"
    );
    let chunk = log.read_turn(&turn(1), 0, 1 << 20).expect("read turn");
    assert_eq!(split(&chunk.bytes), [delta("a"), turn_end("ok")]);
    let next = log.begin_segment(&turn(2)).expect("another turn begins");
    assert_eq!(next.segment(), 2);
}
