use super::*;

const DAY: u64 = 24 * 3600;

fn open_with_retention(fixture: &Fixture, retention: Option<Duration>) -> EventLog {
    EventLog::open(&fixture.session, None, retention).expect("open")
}

fn names(fixture: &Fixture) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(fixture.events_dir())
        .expect("events directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// Four ended segments; the first two are `old` seconds old, the third is
/// recent, the newest is also `old` seconds old.
fn four_segments(fixture: &Fixture, old: u64) {
    let log = fixture.open();
    for n in 1..=4u8 {
        finished_turn(&log, n, &[delta(&n.to_string())]);
    }
    for n in [1u8, 2, 4] {
        age(&fixture.segment_path(u64::from(n), &turn(n)), old);
    }
}

#[test]
fn begin_deletes_old_ended_segments_but_never_the_newest() {
    let fixture = Fixture::new();
    four_segments(&fixture, 2 * DAY);
    let log = open_with_retention(&fixture, Some(Duration::from_secs(DAY)));

    let writer = log.begin_segment(&turn(5)).expect("begin");

    // Segments 1 and 2 are old and ended; 3 is recent; 4 is old but newest
    // when retention ran.
    assert_eq!(writer.segment(), 5, "numbers continue after the newest");
    assert_eq!(
        names(&fixture),
        [
            naming::segment_file_name(3, &turn(3)),
            naming::segment_file_name(4, &turn(4)),
            naming::segment_file_name(5, &turn(5)),
        ]
    );
    assert_eq!(log.oldest(), Offset::new(3, 0));
    assert!(matches!(
        log.read(Offset::new(1, 0), 64),
        Err(ReadError::Expired)
    ));
    assert!(matches!(
        log.read(Offset::new(2, 0), 64),
        Err(ReadError::Expired)
    ));
    let rest = read_to_tail(&log, log.oldest(), 1 << 20);
    assert_eq!(
        rest.iter().map(|chunk| chunk.records).sum::<u64>(),
        4,
        "segments 3 and 4 hold two records each"
    );
    assert_eq!(log.turn_segment(&turn(1)), None);
    assert!(matches!(
        log.read_turn(&turn(1), 0, 64),
        Err(ReadError::NotFound)
    ));
}

#[test]
fn the_newest_segment_is_kept_when_it_is_the_only_one_and_old() {
    let fixture = Fixture::new();
    let log = fixture.open();
    finished_turn(&log, 1, &[delta("a")]);
    age(&fixture.segment_path(1, &turn(1)), 30 * DAY);
    let log = open_with_retention(&fixture, Some(Duration::from_secs(DAY)));

    let writer = log.begin_segment(&turn(2)).expect("begin");

    assert_eq!(writer.segment(), 2, "a number is never reused");
    assert!(fixture.segment_path(1, &turn(1)).exists());
}

#[test]
fn segment_numbers_do_not_repeat_after_every_older_segment_is_deleted() {
    let fixture = Fixture::new();
    four_segments(&fixture, 2 * DAY);
    age(&fixture.segment_path(3, &turn(3)), 2 * DAY);
    let log = open_with_retention(&fixture, Some(Duration::from_secs(DAY)));

    let first = log.begin_segment(&turn(5)).expect("begin");
    assert_eq!(first.segment(), 5);
    drop(first);
    // Segment 5 is now the newest and recent; 4 is old and not the newest.
    let second = log.begin_segment(&turn(6)).expect("begin again");
    assert_eq!(second.segment(), 6);
    assert_eq!(
        names(&fixture),
        [
            naming::segment_file_name(5, &turn(5)),
            naming::segment_file_name(6, &turn(6)),
        ]
    );
}

#[test]
fn a_deleted_segment_between_kept_ones_is_expired_and_reads_skip_it() {
    let fixture = Fixture::new();
    let log = fixture.open();
    let end_of_first = finished_turn(&log, 1, &[delta("1")]);
    finished_turn(&log, 2, &[delta("2")]);
    finished_turn(&log, 3, &[delta("3")]);
    age(&fixture.segment_path(2, &turn(2)), 3 * DAY);
    let log = open_with_retention(&fixture, Some(Duration::from_secs(DAY)));

    let _writer = log.begin_segment(&turn(4)).expect("begin");

    assert!(!fixture.segment_path(2, &turn(2)).exists());
    assert!(fixture.segment_path(1, &turn(1)).exists());
    assert!(matches!(
        log.read(Offset::new(2, 0), 64),
        Err(ReadError::Expired)
    ));
    let across = log
        .read(end_of_first, 1 << 20)
        .expect("read across the gap");
    assert_eq!(split(&across.bytes), [delta("3"), turn_end("ok")]);
}

#[test]
fn no_retention_and_zero_retention_keep_every_segment() {
    for retention in [None, Some(Duration::ZERO)] {
        let fixture = Fixture::new();
        four_segments(&fixture, 365 * DAY);
        let log = open_with_retention(&fixture, retention);

        drop(log.begin_segment(&turn(5)).expect("begin"));

        assert_eq!(names(&fixture).len(), 5, "{retention:?}");
        assert_eq!(log.oldest(), Offset::new(1, 0));
    }
}

#[test]
fn a_segment_in_the_future_is_not_deleted() {
    let fixture = Fixture::new();
    let log = fixture.open();
    finished_turn(&log, 1, &[delta("1")]);
    finished_turn(&log, 2, &[delta("2")]);
    let path = fixture.segment_path(1, &turn(1));
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .and_then(|file| file.set_modified(SystemTime::now() + Duration::from_secs(DAY)))
        .expect("set a future mtime");
    let log = open_with_retention(&fixture, Some(Duration::from_secs(1)));

    drop(log.begin_segment(&turn(3)).expect("begin"));

    assert!(path.exists());
}
