//! The phases of a turn: queued, running, finished.

use super::*;

fn queued() -> Arc<Turn> {
    Arc::new(Turn::new(
        "t1".to_string(),
        TRIGGER_USER,
        CancellationToken::new(),
    ))
}

async fn turn_end_frames(turn: &Turn) -> Vec<WireEvent> {
    turn.read_events(0)
        .await
        .frames
        .iter()
        .filter(|frame| frame.event_type == "turn_end")
        .map(wire)
        .collect()
}

#[test]
fn a_new_turn_is_queued_and_start_running_makes_it_running() {
    let turn = queued();
    let before = turn.summary();
    assert_eq!(before.status, TURN_QUEUED);
    assert_eq!(turn.history_start(), None);
    assert!(!turn.is_running());
    assert!(!turn.is_done());
    assert!(before.finished_at.is_none());
    turn.start_running(7);
    let after = turn.summary();
    assert_eq!(after.status, TURN_RUNNING);
    assert_eq!(turn.history_start(), Some(7));
    assert!(turn.is_running());
    assert!(!turn.is_done());
    assert!(after.started_at >= before.started_at);
    turn.start_running(9);
    assert_eq!(
        turn.history_start(),
        Some(7),
        "a running turn is not restarted"
    );
}

#[tokio::test]
async fn a_queued_turn_that_is_canceled_never_ran() {
    let turn = queued();
    turn.finish(TurnOutcome::Canceled);
    let summary = turn.summary();
    assert_eq!(summary.status, TURN_CANCELED);
    assert!(summary.finished_at.is_some());
    assert_eq!(summary.error, "");
    assert_eq!(turn.history_start(), None);
    assert!(turn.is_done());
    assert!(!turn.is_running());
    let ends = turn_end_frames(&turn).await;
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].status, TURN_CANCELED);
}

#[tokio::test]
async fn a_running_turn_finishes_with_each_outcome() {
    for (outcome, status, error) in [
        (TurnOutcome::Ok, TURN_OK, ""),
        (TurnOutcome::Canceled, TURN_CANCELED, ""),
        (TurnOutcome::Error("boom".to_string()), TURN_ERROR, "boom"),
    ] {
        let turn = queued();
        turn.start_running(3);
        turn.finish(outcome);
        let summary = turn.summary();
        assert_eq!(summary.status, status);
        assert_eq!(summary.error, error);
        assert!(summary.finished_at.is_some());
        assert_eq!(turn.history_start(), Some(3));
        assert!(turn.is_done());
        let ends = turn_end_frames(&turn).await;
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0].status, status);
        assert_eq!(ends[0].error, error);
        let json = serde_json::to_value(&summary).expect("summary json");
        assert_eq!(json.get("error").is_some(), !error.is_empty(), "{json}");
    }
}

#[tokio::test]
async fn finishing_a_finished_turn_changes_nothing() {
    let turn = queued();
    turn.start_running(0);
    let elapsed = turn.finish(TurnOutcome::Error("first".to_string()));
    let first = turn.summary();
    let again = turn.finish(TurnOutcome::Ok);
    assert_eq!(again, elapsed);
    let second = turn.summary();
    assert_eq!(second.status, TURN_ERROR);
    assert_eq!(second.error, "first");
    assert_eq!(second.finished_at, first.finished_at);
    let ends = turn_end_frames(&turn).await;
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].error, "first");
}

#[test]
fn start_running_on_a_finished_turn_changes_nothing() {
    let turn = queued();
    turn.finish(TurnOutcome::Canceled);
    let before = turn.summary();
    turn.start_running(5);
    let after = turn.summary();
    assert_eq!(after.status, TURN_CANCELED);
    assert_eq!(after.started_at, before.started_at);
    assert_eq!(after.finished_at, before.finished_at);
    assert_eq!(turn.history_start(), None);
}

#[test]
fn usage_is_absent_and_zero_until_a_usage_event_arrives() {
    let (turn, metrics) = turn();
    let summary = turn.summary();
    assert!(!summary.usage_present);
    assert_eq!(summary.usage, Usage::default());
    let mut emit = turn.emitter(&metrics);
    emit(Event::ProviderUsage {
        usage: usage(5, 7, 0),
        present: false,
        cached_input_tokens_present: false,
    });
    assert!(!turn.summary().usage_present);
    emit(Event::ProviderUsage {
        usage: usage(5, 7, 0),
        present: true,
        cached_input_tokens_present: false,
    });
    emit(Event::ProviderUsage {
        usage: usage(1, 2, 0),
        present: true,
        cached_input_tokens_present: false,
    });
    drop(emit);
    let summary = turn.summary();
    assert!(summary.usage_present);
    assert_eq!(summary.usage, usage(6, 9, 0));
}
