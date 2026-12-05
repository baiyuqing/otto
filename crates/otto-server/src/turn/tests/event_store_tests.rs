//! The phases of a turn's event store, without a session or a log.

use super::*;
use crate::session_event_log::{LoggingCount, Ticket};
use crate::turn::event_read::ReadRule;
use crate::turn::event_store::{EventHub, FailureReport, ReadPlan, StoredEvent};

/// A ticket of a count no session reads.
fn ticket() -> Ticket {
    LoggingCount::new().ticket()
}

fn report(metrics: &Arc<Metrics>) -> Arc<FailureReport> {
    Arc::new(FailureReport {
        log: Arc::new(otto_platform::log::Logger::discard()),
        ids: vec![("turn_id", "t1".to_string())],
        metrics: Arc::clone(metrics),
    })
}

fn event(kind: &str, padding: usize) -> StoredEvent {
    StoredEvent {
        event_type: kind.to_string(),
        json: format!(r#"{{"type":"{kind}","pad":"{}"}}"#, "x".repeat(padding)),
    }
}

fn failures(metrics: &Metrics) -> bool {
    metrics.render().contains("otto_event_log_failures_total 1")
}

#[test]
fn a_full_pending_queue_fails_once_and_drops_the_queue() {
    let metrics = Arc::new(Metrics::new());
    let hub = EventHub::new();
    assert!(hub.start_logging(report(&metrics), 100, ticket()));
    hub.push(event("text_delta", 60));
    hub.push(event("text_delta", 60));
    hub.push(event("text_delta", 1));
    assert!(failures(&metrics), "{}", metrics.render());
    assert!(hub.next_batch(Duration::ZERO, None).is_none());
    assert!(matches!(
        hub.plan_read(0),
        ReadPlan::Log {
            log: None,
            rule: ReadRule::Closed
        }
    ));
    // A second failure of the same turn is neither logged nor counted.
    hub.fail("late");
    assert!(failures(&metrics), "{}", metrics.render());
}

#[test]
fn a_turn_that_ends_without_a_session_file_falls_back_to_memory() {
    let metrics = Arc::new(Metrics::new());
    let hub = EventHub::new();
    assert!(hub.start_logging(report(&metrics), 1 << 20, ticket()));
    hub.push(event("user_message", 0));
    hub.push(event("turn_end", 0));
    hub.fall_back_to_memory();
    let ReadPlan::Page(page) = hub.plan_read(0) else {
        panic!("memory serves its own events");
    };
    assert_eq!(page.frames.len(), 2);
    assert_eq!(page.frames[1].sequence, 1);
    assert_eq!(page.state, StreamState::Finished);
    assert!(!hub.is_logging());
}

#[test]
fn a_batch_waits_for_the_interval_and_ends_at_turn_end() {
    let metrics = Arc::new(Metrics::new());
    let hub = EventHub::new();
    assert!(hub.start_logging(report(&metrics), 1 << 20, ticket()));
    hub.push(event("agent_started", 0));
    let first = hub.next_batch(Duration::ZERO, None).expect("first batch");
    assert_eq!(first.len(), 1);

    hub.push(event("text_delta", 0));
    hub.push(event("text_delta", 0));
    let started = Instant::now();
    let second = hub
        .next_batch(Duration::from_millis(100), Some(Instant::now()))
        .expect("second batch");
    assert_eq!(
        second.len(),
        2,
        "records that arrived in the gap form one batch"
    );
    assert!(started.elapsed() >= Duration::from_millis(90));

    hub.push(event("turn_end", 0));
    hub.push(event("text_delta", 0));
    let last = hub.next_batch(Duration::ZERO, None).expect("last batch");
    let kinds: Vec<&str> = last.iter().map(|event| event.event_type.as_str()).collect();
    assert_eq!(kinds, ["turn_end"], "nothing is queued after turn_end");
    assert!(!hub.after_append(true));
    assert!(!hub.is_logging());
    assert!(hub.next_batch(Duration::ZERO, None).is_none());
    assert!(!failures(&metrics));
}

#[test]
fn a_dropped_turn_before_turn_end_stops_the_writer_without_a_failure_report() {
    let metrics = Arc::new(Metrics::new());
    let hub = Arc::new(EventHub::new());
    assert!(hub.start_logging(report(&metrics), 1 << 20, ticket()));
    let waiting = {
        let hub = Arc::clone(&hub);
        std::thread::spawn(move || hub.next_batch(Duration::ZERO, None).is_none())
    };
    std::thread::sleep(Duration::from_millis(50));
    hub.abandon();
    assert!(waiting.join().expect("writer"));
    assert!(!metrics.render().contains("otto_event_log_failures_total 1"));
}

#[test]
fn a_dropped_turn_after_turn_end_leaves_its_batch_to_the_writer() {
    let metrics = Arc::new(Metrics::new());
    let hub = EventHub::new();
    assert!(hub.start_logging(report(&metrics), 1 << 20, ticket()));
    hub.push(event("text_delta", 0));
    hub.push(event("turn_end", 0));
    hub.abandon();
    assert!(hub.is_logging(), "a sealed intake is not abandoned");

    // The previous sync started just now and the interval is long: the final
    // batch is still taken at once.
    let started = Instant::now();
    let batch = hub
        .next_batch(Duration::from_secs(60), Some(Instant::now()))
        .expect("the queued batch");
    assert!(started.elapsed() < Duration::from_secs(5));
    let kinds: Vec<&str> = batch
        .iter()
        .map(|event| event.event_type.as_str())
        .collect();
    assert_eq!(kinds, ["text_delta", "turn_end"]);
    assert!(!hub.after_append(true));
    assert!(!failures(&metrics));
}

#[test]
fn the_logging_count_drops_at_every_transition_out_of_logging() {
    let metrics = Arc::new(Metrics::new());
    let count = LoggingCount::new();

    let logged = EventHub::new();
    assert!(logged.start_logging(report(&metrics), 1 << 20, count.ticket()));
    assert_eq!(count.turns(), 1);
    logged.push(event("turn_end", 0));
    logged.next_batch(Duration::ZERO, None).expect("batch");
    assert_eq!(count.turns(), 1, "the batch is not durable yet");
    logged.after_append(true);
    assert_eq!(count.turns(), 0);

    let failed = EventHub::new();
    assert!(failed.start_logging(report(&metrics), 1 << 20, count.ticket()));
    failed.fail("write error");
    assert_eq!(count.turns(), 0);

    let overflowed = EventHub::new();
    assert!(overflowed.start_logging(report(&metrics), 1, count.ticket()));
    overflowed.push(event("text_delta", 10));
    assert_eq!(count.turns(), 0);

    let in_memory = EventHub::new();
    assert!(in_memory.start_logging(report(&metrics), 1 << 20, count.ticket()));
    in_memory.push(event("turn_end", 0));
    in_memory.fall_back_to_memory();
    assert_eq!(count.turns(), 0);

    let abandoned = EventHub::new();
    assert!(abandoned.start_logging(report(&metrics), 1 << 20, count.ticket()));
    abandoned.abandon();
    assert_eq!(count.turns(), 0);

    // A hub that is not in `Memory` with no events does not start, and does
    // not keep a count.
    assert!(!abandoned.start_logging(report(&metrics), 1 << 20, count.ticket()));
    assert_eq!(count.turns(), 0);
}

#[tokio::test]
async fn settled_waits_for_the_count_to_reach_zero() {
    let count = LoggingCount::new();
    assert!(count.settled(Duration::ZERO).await);
    let ticket = count.ticket();
    assert!(!count.settled(Duration::from_millis(20)).await);
    let waiting = {
        let count = Arc::clone(&count);
        tokio::spawn(async move { count.settled(Duration::from_secs(10)).await })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop(ticket);
    assert!(waiting.await.expect("task"));
}

#[tokio::test]
async fn events_after_turn_end_are_dropped_in_memory() {
    let (turn, _) = turn();
    turn.finish(None, false);
    turn.push_event(WireEvent::user_message("late", false));
    let page = turn.read_events(0).await;
    assert_eq!(page.frames.len(), 1);
    assert_eq!(page.frames[0].event_type, "turn_end");
    assert_eq!(page.state, StreamState::Finished);
}

#[tokio::test]
async fn a_turn_that_ends_while_queued_serves_its_turn_end_from_memory() {
    let turn = Arc::new(Turn::queued(
        "t1".to_string(),
        TRIGGER_USER,
        CancellationToken::new(),
    ));
    turn.finish(Some(String::new()), true);
    let page = turn.read_events(0).await;
    assert_eq!(page.frames.len(), 1);
    assert_eq!(wire(&page.frames[0]).status, TURN_CANCELED);
    assert_eq!(page.state, StreamState::Finished);
}

#[tokio::test]
async fn a_record_never_contains_a_newline() {
    let (turn, _) = turn();
    let mut event = WireEvent {
        event_type: "tool_call_started".to_string(),
        ..WireEvent::default()
    };
    event.tool_args = Some(
        serde_json::value::RawValue::from_string("{\n  \"a\": 1,\n  \"b\": [2]\n}".to_string())
            .expect("raw json"),
    );
    turn.push_event(event);
    let page = turn.read_events(0).await;
    let json = &page.frames[0].json;
    assert!(!json.contains('\n'), "{json:?}");
    let value: serde_json::Value = serde_json::from_str(json).expect("json");
    assert_eq!(value["tool_args"], serde_json::json!({"a": 1, "b": [2]}));
}

#[test]
fn a_store_without_events_is_open_and_still_expects_a_segment() {
    let hub = EventHub::new();
    let ReadPlan::Page(page) = hub.plan_read(0) else {
        panic!("an empty store serves an empty page");
    };
    assert!(page.frames.is_empty());
    assert_eq!(page.state, StreamState::Open);
    assert_eq!(hub.segment_outlook(), SegmentOutlook::Pending);
}

#[test]
fn memory_pages_are_open_until_turn_end_and_finished_after() {
    let hub = EventHub::new();
    hub.push(event("user_message", 0));
    let ReadPlan::Page(open) = hub.plan_read(0) else {
        panic!("memory serves its own events");
    };
    assert_eq!(open.frames.len(), 1);
    assert_eq!(open.state, StreamState::Open);
    hub.push(event("turn_end", 0));
    hub.push(event("late", 0));
    let ReadPlan::Page(sealed) = hub.plan_read(1) else {
        panic!("memory serves its own events");
    };
    assert_eq!(sealed.frames.len(), 1);
    assert_eq!(sealed.frames[0].event_type, "turn_end");
    assert_eq!(sealed.state, StreamState::Finished);
}

#[test]
fn a_turn_end_in_an_empty_store_seals_memory_and_ends_the_outlook() {
    let metrics = Arc::new(Metrics::new());
    let hub = EventHub::new();
    hub.push(event("turn_end", 0));
    let ReadPlan::Page(page) = hub.plan_read(0) else {
        panic!("memory serves its own events");
    };
    assert_eq!(page.frames.len(), 1);
    assert_eq!(page.state, StreamState::Finished);
    assert_eq!(hub.segment_outlook(), SegmentOutlook::None);
    assert!(!hub.start_logging(report(&metrics), 1 << 20, ticket()));
}

#[test]
fn start_logging_is_refused_once_an_event_is_in_memory() {
    let metrics = Arc::new(Metrics::new());
    let hub = EventHub::new();
    hub.push(event("user_message", 0));
    assert!(!hub.start_logging(report(&metrics), 1 << 20, ticket()));
    assert!(!hub.is_logging());
    assert_eq!(hub.segment_outlook(), SegmentOutlook::None);
}
