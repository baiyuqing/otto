use super::*;
use crate::terminal::tui::workflow_observer::timeline::TimelineScroll;
use otto_runtime::workflow::observer::{Event, EventPage};

fn ev(seq: i64) -> Event {
    Event {
        seq,
        occurred_at: "2026-11-30T11:30:05Z".into(),
        kind: format!("ev{seq:03}"),
        step_id: "s1".into(),
        status: "running".into(),
    }
}

fn events_page(range: std::ops::RangeInclusive<i64>, more: bool) -> EventPage {
    let events: Vec<Event> = range.map(ev).collect();
    EventPage {
        next_after: events.last().map_or(0, |e| e.seq),
        events,
        more,
    }
}

fn open() -> Page {
    let mut page = page_with(vec![node("s1", &[], "running")]);
    page.key(KeyCode::Char('t'));
    page
}

fn from(run: &str, after: i64, immediate: bool) -> TimelineFetch {
    TimelineFetch::From {
        run: run.into(),
        after,
        immediate,
    }
}

#[test]
fn fetch_cursor_and_immediate_flag() {
    let mut page = page_with(vec![node("s1", &[], "running")]);
    assert_eq!(page.timeline_fetch(), TimelineFetch::None);
    page.key(KeyCode::Char('t'));
    assert_eq!(page.view, View::Timeline);
    assert_eq!(page.timeline_fetch(), from("a", 0, true));
    page.apply_events("a", Some(events_page(1..=2, true)));
    assert_eq!(page.timeline_fetch(), from("a", 2, true));
    page.apply_events("a", Some(events_page(3..=3, false)));
    assert_eq!(page.timeline_fetch(), from("a", 3, false));
    // A reply for another run is ignored.
    page.apply_events("b", Some(events_page(4..=9, false)));
    assert_eq!(page.timeline_fetch(), from("a", 3, false));
    page.key(KeyCode::Esc);
    assert_eq!(page.view, View::Graph);
    assert_eq!(page.timeline_fetch(), TimelineFetch::None);
}

#[test]
fn reopening_continues_for_the_same_run_and_restarts_for_another() {
    let mut page = open();
    page.apply_events("a", Some(events_page(1..=5, false)));
    page.key(KeyCode::Esc);
    page.key(KeyCode::Char('t'));
    assert_eq!(page.timeline_fetch(), from("a", 5, false));
    assert_eq!(page.timeline.events.len(), 5);

    page.key(KeyCode::Esc);
    page.key(KeyCode::Char('r'));
    page.key(KeyCode::Down);
    assert_eq!(page.key(KeyCode::Enter), Action::Refresh);
    page.apply_detail("b", Some(detail("b", vec![node("s1", &[], "running")])));
    page.key(KeyCode::Char('t'));
    assert_eq!(page.timeline_fetch(), from("b", 0, true));
    assert!(page.timeline.events.is_empty());
}

#[test]
fn keeps_only_the_newest_200_events() {
    let mut page = open();
    page.apply_events("a", Some(events_page(1..=150, true)));
    page.apply_events("a", Some(events_page(151..=250, false)));
    assert_eq!(page.timeline.events.len(), 200);
    assert_eq!(page.timeline.events[0].seq, 51);
    assert_eq!(page.timeline_fetch(), from("a", 250, false));
    // Events at or below the last kept seq are not added twice.
    page.apply_events("a", Some(events_page(240..=250, false)));
    assert_eq!(page.timeline.events.len(), 200);
}

#[test]
fn tail_follows_and_pgup_pins_until_pgdn_returns() {
    let mut page = open();
    page.apply_events("a", Some(events_page(1..=30, false)));
    let text = draw(&mut page, 100, 10);
    assert!(text.contains("Events · a"));
    assert!(
        text.lines()
            .last()
            .unwrap()
            .contains("11:30:05 s1 ev030 running")
    );

    page.key(KeyCode::PageUp);
    assert!(matches!(page.timeline.scroll, TimelineScroll::At(_)));
    let pinned = draw(&mut page, 100, 10);
    assert!(!pinned.contains("ev030"));
    page.apply_events("a", Some(events_page(31..=40, false)));
    assert_eq!(
        draw(&mut page, 100, 10),
        pinned,
        "new events do not move a pinned view"
    );

    for _ in 0..10 {
        page.key(KeyCode::PageDown);
    }
    assert_eq!(page.timeline.scroll, TimelineScroll::Tail);
    assert!(
        draw(&mut page, 100, 10)
            .lines()
            .last()
            .unwrap()
            .contains("ev040")
    );
}

#[test]
fn run_level_events_loading_error_and_not_found() {
    let mut page = open();
    assert!(draw(&mut page, 100, 10).contains("Loading events…"));
    let mut run_event = ev(1);
    run_event.step_id = String::new();
    run_event.kind = "run_failed".into();
    run_event.status = "failed".into();
    page.apply_events(
        "a",
        Some(EventPage {
            events: vec![run_event],
            next_after: 1,
            more: false,
        }),
    );
    assert!(draw(&mut page, 100, 10).contains("11:30:05 run run_failed failed"));
    page.set_timeline_error("a", "boom".into());
    let text = draw(&mut page, 100, 10);
    assert!(text.contains("Events unavailable: boom"));
    assert!(text.contains("run_failed"));
    page.apply_events("a", None);
    assert!(draw(&mut page, 100, 10).contains("Run not found"));
}
