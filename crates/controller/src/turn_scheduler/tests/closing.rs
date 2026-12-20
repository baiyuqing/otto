//! Error texts, the claim handle, held items, and how the scheduler ends:
//! the `stop` token, `stopped`, dropping the scheduler and a controller that
//! closes during a wake check.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::support::{
    Event, PERSIST_FAILS, TestHost, WorldOptions, prompt, request, world, world_with,
};
use super::{
    ClaimKind, Discard, Enqueued, ScheduleError, TurnScheduler, claim_request, journal_ids, queued,
    wait_idle,
};

#[test]
fn schedule_errors_display_their_documented_texts() {
    let cases: [(ScheduleError<String>, &str); 8] = [
        (ScheduleError::Closed, crate::CLOSED),
        (ScheduleError::Busy, crate::PROMPT_ACTIVE),
        (ScheduleError::QueueFull, "the turn queue is full"),
        (
            ScheduleError::Tracked("a".into()),
            "the input id is already tracked",
        ),
        (
            ScheduleError::Delivered,
            "the transcript already holds this input id",
        ),
        (
            ScheduleError::NotPersisted,
            crate::turn_queue::PROMPT_NOT_PERSISTED,
        ),
        (
            ScheduleError::CommitUnknown("a".into()),
            crate::turn_queue::PROMPT_COMMIT_UNKNOWN,
        ),
        (ScheduleError::Cancelled, "the wait was cancelled"),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text, "{error:?}");
    }
}

#[tokio::test]
async fn a_journal_error_displays_its_redacted_message() {
    let world = world().await;
    let (scheduler, _host, _events) = world.open();
    let _claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    scheduler.enqueue(request("a")).expect("queued");
    world.persist.store(PERSIST_FAILS, Ordering::SeqCst);
    let error = scheduler.cancel_item("a").expect_err("the write fails");
    assert!(error.message().contains("disk full"), "{error:?}");
    assert_eq!(error.to_string(), error.message());
}

#[tokio::test]
async fn a_claim_returns_the_handle_it_was_given() {
    let world = world().await;
    let (scheduler, _host, _events) = world.open();
    let claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    assert_eq!(claim.handle(), Some(&"direct".to_string()));
}

/// A cancelled `stop` token refuses new work at once, before the driver task
/// has run and marked the state closed.
#[tokio::test]
async fn a_cancelled_stop_token_refuses_claims_and_inputs_before_the_driver_runs() {
    let world = world().await;
    let (host, _events) = TestHost::new(&world.controller);
    let stop = CancellationToken::new();
    let scheduler = TurnScheduler::open(Arc::clone(&world.controller), host, stop.clone());
    stop.cancel();
    assert!(!scheduler.snapshot().closed, "the driver has not run yet");
    assert!(matches!(
        scheduler.claim(claim_request(ClaimKind::Turn)),
        Err(ScheduleError::Closed)
    ));
    assert_eq!(scheduler.enqueue(request("a")), Err(ScheduleError::Closed));
    scheduler.stopped().await;
    assert!(scheduler.snapshot().closed);
}

#[tokio::test]
async fn a_restored_input_keeps_its_saved_turn_id_and_an_empty_one_is_none() {
    let mut without_turn = prompt("b");
    without_turn.turn_id = String::new();
    let world = world_with(WorldOptions {
        saved: vec![prompt("a"), without_turn],
        ..WorldOptions::default()
    })
    .await;
    let (scheduler, host, mut events) = world.open();
    assert_eq!(events.next().await, queued("a"));
    assert_eq!(events.next().await, queued("b"));
    wait_idle(&scheduler).await;
    assert_eq!(
        *host.turn_ids.lock().unwrap(),
        [
            ("a".to_string(), Some("turn-a".to_string())),
            ("b".to_string(), None)
        ]
    );
}

#[tokio::test]
async fn cancel_item_removes_a_held_restored_input_and_its_journal_entry() {
    let world = world_with(WorldOptions {
        saved: vec![prompt("a"), prompt("b")],
        ..WorldOptions::default()
    })
    .await;
    let (scheduler, host, mut events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    // The driver has not run yet, so both inputs are still held.
    assert_eq!(scheduler.snapshot().held, ["restored:a", "restored:b"]);
    assert_eq!(
        scheduler.cancel_item("a"),
        Ok(Some("restored:a".to_string()))
    );
    assert_eq!(
        events.try_next(),
        Some(Event::Discarded(
            "restored:a".to_string(),
            Discard::Cancelled
        ))
    );
    assert_eq!(scheduler.snapshot().held, ["restored:b"]);
    assert_eq!(journal_ids(&world), ["b"]);
    assert_eq!(events.next().await, queued("b"));
    host.release();
    wait_idle(&scheduler).await;
}

#[tokio::test(start_paused = true)]
async fn stopped_resolves_only_after_the_driver_ends() {
    let world = world().await;
    let (scheduler, _host, _events) = world.open();
    assert!(
        tokio::time::timeout(Duration::from_secs(10), scheduler.stopped())
            .await
            .is_err(),
        "the driver of an open scheduler keeps running"
    );
    scheduler.close();
    tokio::time::timeout(Duration::from_secs(10), scheduler.stopped())
        .await
        .expect("the driver ends after close");
}

#[tokio::test]
async fn dropping_the_scheduler_closes_it() {
    let world = world().await;
    let (scheduler, _host, mut events) = world.open();
    let claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    assert_eq!(
        scheduler.enqueue(request("a")),
        Ok(Enqueued::Waiting { position: 0 })
    );
    drop(scheduler);
    assert!(claim.cancel_token().is_cancelled());
    assert_eq!(
        events.try_next(),
        Some(Event::Discarded("a".to_string(), Discard::Closed))
    );
}

/// `prepare_wake` reports `CLOSED` once a close was requested, even while an
/// operation still holds admission. The scheduler then closes instead of
/// retrying or reporting a wake failure.
#[tokio::test(start_paused = true)]
async fn a_controller_closing_during_a_wake_check_closes_the_scheduler() {
    let world = world().await;
    world.notify("pending");
    let admission = world.controller.begin_operation().expect("admitted");
    world.controller.request_close();
    let (scheduler, _host, mut events) = world.open();
    tokio::time::timeout(Duration::from_secs(600), scheduler.stopped())
        .await
        .expect("the scheduler closes after the wake check");
    assert!(scheduler.snapshot().closed);
    assert_eq!(events.try_next(), None, "no wake ran and none failed");
    drop(admission);
}
