//! Scheduler tests with a recording host. The tests with a paused clock read
//! exact times from the clock, which moves only when every task waits.

mod support;

use std::sync::atomic::Ordering;
use std::time::Duration;

use otto_core::model::{InputDelivery, InputProvenance, InputTransport};
use otto_transcript::Session;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::{
    ClaimKind, ClaimRequest, Discard, Enqueued, MAX_REMEMBERED_INPUTS, RunResult, RunningKind,
    ScheduleError, Snapshot, TurnScheduler,
};
use support::{
    Event, PERSIST_FAILS, PERSIST_OK, PERSIST_UNKNOWN, TestHost, WorldOptions, prompt, request,
    world, world_with,
};

type Scheduler = TurnScheduler<TestHost>;

fn claim_request(kind: ClaimKind) -> ClaimRequest<String> {
    ClaimRequest {
        kind,
        key: Some("direct".to_string()),
        input_id: None,
        handle: Some("direct".to_string()),
    }
}

fn queued(key: &str) -> Event {
    Event::Queued(key.to_string())
}

/// Lets every ready task run until all of them wait.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

async fn wait_for(scheduler: &Scheduler, ready: impl Fn(&Snapshot<String>) -> bool) {
    let mut changes = scheduler.changes();
    tokio::time::timeout(Duration::from_secs(1000), async {
        loop {
            if ready(&scheduler.snapshot()) {
                return;
            }
            changes.changed().await.expect("the scheduler is alive");
        }
    })
    .await
    .expect("the state the test waits for");
}

async fn wait_idle(scheduler: &Scheduler) {
    wait_for(scheduler, |snapshot| {
        snapshot.running.is_none() && snapshot.waiting.is_empty() && snapshot.held.is_empty()
    })
    .await;
}

fn journal_ids(world: &support::World) -> Vec<String> {
    world
        .journal
        .queued()
        .into_iter()
        .map(|entry| entry.notification.id)
        .collect()
}

// Rule 6 and 17: restored inputs run first in journal order, the notice is
// queued before the first of them starts, and later inputs follow.
#[tokio::test]
async fn restored_inputs_run_first_in_journal_order_and_the_notice_precedes_the_first() {
    let world = world_with(WorldOptions {
        saved: vec![prompt("a"), prompt("b")],
        ..WorldOptions::default()
    })
    .await;
    let (scheduler, host, mut events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    assert_eq!(scheduler.snapshot().held, ["restored:a", "restored:b"]);
    // Arrives while the restored inputs are held, so it queues behind them.
    assert_eq!(
        scheduler.enqueue(request("c")),
        Ok(Enqueued::Waiting { position: 2 })
    );

    assert_eq!(events.next().await, queued("a"));
    let started = host.notifications_at_start.lock().unwrap().clone();
    assert_eq!(started.len(), 1);
    assert!(
        started[0]
            .1
            .iter()
            .any(|text| text.starts_with("Otto stopped before 2 queued prompts")),
        "{started:?}"
    );
    assert_eq!(scheduler.snapshot().waiting, ["restored:b", "c"]);
    host.release();
    assert_eq!(events.next().await, queued("b"));
    host.release();
    assert_eq!(events.next().await, queued("c"));
    host.release();
    wait_idle(&scheduler).await;
    assert!(
        journal_ids(&world).is_empty(),
        "every run removes its entry"
    );
}

// Rule 2 and D2: the limit counts restored inputs, restoring has no limit.
#[tokio::test]
async fn restoring_has_no_limit_and_restored_inputs_count_toward_the_limit() {
    let saved: Vec<_> = (0..20).map(|index| prompt(&format!("p{index}"))).collect();
    let world = world_with(WorldOptions {
        saved,
        ..WorldOptions::default()
    })
    .await;
    let (scheduler, host, mut events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    assert_eq!(scheduler.snapshot().held.len(), 20, "all 20 are restored");
    assert_eq!(
        scheduler.enqueue(request("new")),
        Err(ScheduleError::QueueFull)
    );
    for index in 0..20 {
        assert_eq!(events.next().await, queued(&format!("p{index}")));
        host.release();
    }
    wait_idle(&scheduler).await;
}

#[tokio::test]
async fn fifteen_restored_inputs_leave_room_for_one_more() {
    let saved: Vec<_> = (0..15).map(|index| prompt(&format!("p{index}"))).collect();
    let world = world_with(WorldOptions {
        saved,
        ..WorldOptions::default()
    })
    .await;
    let (scheduler, host, _events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    assert_eq!(
        scheduler.enqueue(request("n1")),
        Ok(Enqueued::Waiting { position: 15 })
    );
    assert_eq!(
        scheduler.enqueue(request("n2")),
        Err(ScheduleError::QueueFull)
    );
}

// Rule 3: an idle scheduler starts the input without a journal write.
#[tokio::test]
async fn an_input_that_does_not_wait_starts_at_once_and_is_not_saved() {
    let world = world().await;
    let (scheduler, host, mut events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    assert_eq!(scheduler.enqueue(request("a")), Ok(Enqueued::Started));
    assert!(journal_ids(&world).is_empty());
    assert_eq!(events.next().await, queued("a"));
    assert!(journal_ids(&world).is_empty());

    // The next one waits, so it is saved, and its run removes the entry.
    assert_eq!(
        scheduler.enqueue(request("b")),
        Ok(Enqueued::Waiting { position: 0 })
    );
    assert_eq!(journal_ids(&world), ["b"]);
    host.release();
    assert_eq!(events.next().await, queued("b"));
    host.release();
    wait_idle(&scheduler).await;
    assert!(journal_ids(&world).is_empty());
}

// An input that waits is marked as queued, one that starts at once is not.
#[tokio::test]
async fn only_an_input_that_waits_is_marked_as_queued() {
    let world = world().await;
    let (scheduler, host, mut events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    let provenance = InputProvenance::remote(InputTransport::Http, None);
    for key in ["a", "b"] {
        let mut input = request(key);
        input.input_provenance = Some(provenance);
        scheduler.enqueue(input).expect("accepted");
    }
    assert_eq!(events.next().await, queued("a"));
    host.release();
    assert_eq!(events.next().await, queued("b"));
    let seen = host.provenance.lock().unwrap().clone();
    assert_eq!(
        seen[0].1.expect("provenance").delivery,
        InputDelivery::Direct
    );
    assert_eq!(
        seen[1].1.expect("provenance").delivery,
        InputDelivery::Queued
    );
    host.release();
}

// Rule 4 and D3.
#[tokio::test]
async fn a_failed_journal_save_queues_nothing() {
    let world = world().await;
    let (scheduler, _host, mut events) = world.open();
    let claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    world.persist.store(PERSIST_FAILS, Ordering::SeqCst);
    assert_eq!(
        scheduler.enqueue(request("a")),
        Err(ScheduleError::NotPersisted)
    );
    assert!(scheduler.snapshot().waiting.is_empty());
    world.persist.store(PERSIST_OK, Ordering::SeqCst);
    assert!(journal_ids(&world).is_empty());
    drop(claim);
    settle().await;
    assert_eq!(events.try_next(), None, "nothing was queued to run");
}

#[tokio::test]
async fn an_unknown_journal_outcome_queues_the_input_and_reports_it() {
    let world = world().await;
    let (scheduler, _host, mut events) = world.open();
    let claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    world.persist.store(PERSIST_UNKNOWN, Ordering::SeqCst);
    assert_eq!(
        scheduler.enqueue(request("a")),
        Err(ScheduleError::CommitUnknown("a".to_string()))
    );
    assert_eq!(scheduler.snapshot().waiting, ["a"]);
    // The same input id retried is the queued item.
    assert_eq!(
        scheduler.enqueue(request("a")),
        Err(ScheduleError::Tracked("a".to_string()))
    );
    world.persist.store(PERSIST_OK, Ordering::SeqCst);
    drop(claim);
    assert_eq!(events.next().await, queued("a"));
    wait_idle(&scheduler).await;
    assert!(journal_ids(&world).is_empty(), "the run removed the entry");
}

// Rule 5 and D4.
#[tokio::test]
async fn a_repeated_input_id_returns_the_tracked_item_even_when_the_queue_is_full() {
    let world = world().await;
    let (scheduler, _host, _events) = world.open();
    let _claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    assert_eq!(
        scheduler.enqueue(request("k1")),
        Ok(Enqueued::Waiting { position: 0 })
    );
    for index in 1..16 {
        scheduler
            .enqueue(request(&format!("n{index}")))
            .expect("room");
    }
    assert_eq!(
        scheduler.enqueue(request("x")),
        Err(ScheduleError::QueueFull)
    );
    let mut retry = request("other-key");
    retry.input_id = Some("k1".to_string());
    assert_eq!(
        scheduler.enqueue(retry),
        Err(ScheduleError::Tracked("k1".to_string()))
    );
}

#[tokio::test]
async fn an_input_id_the_transcript_holds_is_delivered() {
    let world = world().await;
    world
        .controller
        .current_session()
        .append_input_if_absent("d1", otto_assembly::fixtures::user("hello"))
        .await
        .expect("delivered");
    let (scheduler, _host, _events) = world.open();
    assert_eq!(
        scheduler.enqueue(request("d1")),
        Err(ScheduleError::Delivered)
    );
    let mut claim = claim_request(ClaimKind::Turn);
    claim.input_id = Some("d1".to_string());
    assert!(matches!(
        scheduler.claim(claim),
        Err(ScheduleError::Delivered)
    ));
}

#[tokio::test]
async fn the_last_256_finished_input_ids_are_remembered() {
    let world = world().await;
    let (scheduler, _host, mut events) = world.open();
    for index in 0..=MAX_REMEMBERED_INPUTS {
        let key = format!("i{index}");
        assert_eq!(scheduler.enqueue(request(&key)), Ok(Enqueued::Started));
        assert_eq!(events.next().await, queued(&key));
        wait_idle(&scheduler).await;
    }
    // 257 inputs ran: the first was forgotten, the last 256 are tracked.
    assert_eq!(
        scheduler.enqueue(request("i1")),
        Err(ScheduleError::Tracked("i1".to_string()))
    );
    let mut again = request("again");
    again.input_id = Some("i0".to_string());
    assert_eq!(scheduler.enqueue(again), Ok(Enqueued::Started));
}

// A claim is tracked by its input id while it runs and after it ends.
#[tokio::test]
async fn a_claim_with_an_input_id_is_tracked_while_it_runs_and_after() {
    let world = world().await;
    let (scheduler, _host, _events) = world.open();
    let mut first = claim_request(ClaimKind::Turn);
    first.input_id = Some("c1".to_string());
    let claim = scheduler.claim(first.clone()).expect("idle");
    assert!(matches!(
        scheduler.claim(first.clone()),
        Err(ScheduleError::Tracked(handle)) if handle == "direct"
    ));
    drop(claim);
    assert!(matches!(
        scheduler.claim(first),
        Err(ScheduleError::Tracked(handle)) if handle == "direct"
    ));
}

#[tokio::test]
async fn a_claim_is_busy_while_anything_runs_waits_or_is_restored() {
    let world = world_with(WorldOptions {
        saved: vec![prompt("a")],
        ..WorldOptions::default()
    })
    .await;
    let (scheduler, host, mut events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    // The restored input is held until the driver runs.
    assert!(matches!(
        scheduler.claim(claim_request(ClaimKind::Turn)),
        Err(ScheduleError::Busy)
    ));
    assert_eq!(events.next().await, queued("a"));
    assert!(matches!(
        scheduler.claim(claim_request(ClaimKind::Compaction)),
        Err(ScheduleError::Busy)
    ));
    host.release();
    wait_idle(&scheduler).await;
    let claim = scheduler
        .claim(claim_request(ClaimKind::Compaction))
        .expect("idle");
    assert_eq!(claim.kind(), ClaimKind::Compaction);
    let running = scheduler.snapshot().running.expect("running");
    assert_eq!(running.kind, RunningKind::Compaction);
}

// Rule 7.
#[tokio::test]
async fn cancel_item_changes_nothing_when_the_journal_cannot_be_updated() {
    let world = world().await;
    let (scheduler, _host, mut events) = world.open();
    let _claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    scheduler.enqueue(request("a")).expect("queued");
    scheduler.enqueue(request("b")).expect("queued");

    world.persist.store(PERSIST_FAILS, Ordering::SeqCst);
    assert!(scheduler.cancel_item("a").is_err());
    assert_eq!(scheduler.snapshot().waiting, ["a", "b"]);
    assert_eq!(events.try_next(), None);
    assert_eq!(journal_ids(&world), ["a", "b"]);

    world.persist.store(PERSIST_OK, Ordering::SeqCst);
    assert_eq!(scheduler.cancel_item("a"), Ok(Some("a".to_string())));
    assert_eq!(
        events.next().await,
        Event::Discarded("a".to_string(), Discard::Cancelled)
    );
    assert_eq!(scheduler.snapshot().waiting, ["b"]);
    assert_eq!(journal_ids(&world), ["b"]);
    assert_eq!(scheduler.cancel_item("unknown"), Ok(None));
}

#[tokio::test]
async fn journal_errors_tell_whether_the_outcome_is_unknown() {
    let world = world().await;
    let (scheduler, _host, _events) = world.open();
    let _claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    scheduler.enqueue(request("a")).expect("queued");

    world.persist.store(PERSIST_FAILS, Ordering::SeqCst);
    let failed = scheduler.cancel_item("a").expect_err("the write fails");
    assert!(!failed.commit_unknown());
    assert!(failed.message().contains("disk full"));
    let failed = scheduler.cancel_all().expect_err("the write fails");
    assert!(!failed.commit_unknown());

    world.persist.store(PERSIST_UNKNOWN, Ordering::SeqCst);
    let unknown = scheduler
        .cancel_item("a")
        .expect_err("the outcome is unknown");
    assert!(unknown.commit_unknown());
    assert!(unknown.message().contains("directory sync"));
    let unknown = scheduler.cancel_all().expect_err("the outcome is unknown");
    assert!(unknown.commit_unknown());
}

#[tokio::test]
async fn cancel_all_keeps_the_queue_when_the_journal_cannot_be_cleared_but_cancels_what_runs() {
    let world = world().await;
    let (scheduler, _host, mut events) = world.open();
    let claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    scheduler.enqueue(request("a")).expect("queued");
    scheduler.enqueue(request("b")).expect("queued");

    world.persist.store(PERSIST_FAILS, Ordering::SeqCst);
    assert!(scheduler.cancel_all().is_err());
    assert!(
        claim.cancel_token().is_cancelled(),
        "the running turn is cancelled"
    );
    assert_eq!(scheduler.snapshot().waiting, ["a", "b"]);
    assert_eq!(events.try_next(), None);

    world.persist.store(PERSIST_OK, Ordering::SeqCst);
    assert_eq!(scheduler.cancel_all(), Ok(2));
    assert_eq!(
        events.next().await,
        Event::Discarded("a".to_string(), Discard::Cancelled)
    );
    assert_eq!(
        events.next().await,
        Event::Discarded("b".to_string(), Discard::Cancelled)
    );
    assert!(scheduler.snapshot().waiting.is_empty());
    assert!(journal_ids(&world).is_empty());
}

#[tokio::test]
async fn cancel_item_cancels_the_running_item_and_the_next_one_starts() {
    let world = world().await;
    let (scheduler, host, mut events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    scheduler.enqueue(request("a")).expect("started");
    assert_eq!(events.next().await, queued("a"));
    scheduler.enqueue(request("b")).expect("queued");
    assert_eq!(scheduler.cancel_item("a"), Ok(Some("a".to_string())));
    assert_eq!(events.next().await, queued("b"));
    scheduler.cancel_all().expect("cleared");
    wait_idle(&scheduler).await;
}

// Rule 8.
#[tokio::test]
async fn close_keeps_the_journal_and_discards_waiting_items_as_closed() {
    let world = world().await;
    let (scheduler, _host, mut events) = world.open();
    let claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    scheduler.enqueue(request("a")).expect("queued");
    scheduler.enqueue(request("b")).expect("queued");

    scheduler.close();
    assert!(claim.cancel_token().is_cancelled());
    assert_eq!(
        events.next().await,
        Event::Discarded("a".to_string(), Discard::Closed)
    );
    assert_eq!(
        events.next().await,
        Event::Discarded("b".to_string(), Discard::Closed)
    );
    assert!(scheduler.snapshot().closed);
    assert_eq!(journal_ids(&world), ["a", "b"]);
    scheduler.stopped().await;
    assert_eq!(scheduler.enqueue(request("c")), Err(ScheduleError::Closed));
    assert!(matches!(
        scheduler.claim(claim_request(ClaimKind::Turn)),
        Err(ScheduleError::Closed)
    ));
    drop(claim);

    // The next open restores both inputs and runs them in order.
    let (reopened, _host, mut events) = world.open();
    assert_eq!(reopened.snapshot().held, ["restored:a", "restored:b"]);
    assert_eq!(events.next().await, queued("a"));
    assert_eq!(events.next().await, queued("b"));
}

// Rule 9 and D8.
#[tokio::test]
async fn every_kind_of_claim_ends_with_a_wake_check() {
    for kind in [ClaimKind::Turn, ClaimKind::Compaction] {
        let world = world().await;
        let (scheduler, _host, mut events) = world.open();
        settle().await;
        let claim = scheduler.claim(claim_request(kind)).expect("idle");
        world.notify("sub-agent finished");
        settle().await;
        assert_eq!(
            events.try_next(),
            None,
            "no wake turn runs during a {kind:?} claim"
        );
        drop(claim);
        assert_eq!(events.next().await, Event::Wake, "after a {kind:?} claim");
    }
}

#[tokio::test]
async fn a_queued_item_and_a_wake_turn_end_with_a_wake_check() {
    let world = world().await;
    let (scheduler, host, mut events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    scheduler.enqueue(request("a")).expect("started");
    assert_eq!(events.next().await, queued("a"));
    world.notify("arrived while the item ran");
    settle().await;
    assert_eq!(events.try_next(), None);
    host.release();
    assert_eq!(events.next().await, Event::Wake);

    // A wake turn that leaves notifications pending is followed by another.
    host.hold_wake.store(true, Ordering::SeqCst);
    host.drain_on_wake.store(false, Ordering::SeqCst);
    world.notify("one");
    assert_eq!(events.next().await, Event::Wake);
    host.release();
    assert_eq!(events.next().await, Event::Wake);
    wait_for(
        &scheduler,
        |snapshot| matches!(&snapshot.running, Some(running) if running.kind == RunningKind::Wake),
    )
    .await;
}

// Rule 12 and D5.
#[tokio::test(start_paused = true)]
async fn a_failed_wake_is_retried_after_5_30_and_120_seconds_and_then_not_again() {
    let world = world().await;
    world.notify("pending");
    let (scheduler, host, mut events) = world.open();
    host.drain_on_wake.store(false, Ordering::SeqCst);
    host.script_wakes((0..4).map(|_| RunResult::Error("provider unavailable".to_string())));
    let start = Instant::now();
    for offset in [0, 5, 35, 155] {
        assert_eq!(events.next().await, Event::Wake);
        assert_eq!(start.elapsed(), Duration::from_secs(offset));
        assert!(matches!(
            events.next().await,
            Event::WakeFailed(text) if text.contains("provider unavailable")
        ));
    }
    assert_eq!(
        events.arrives_within(Duration::from_secs(1000)).await,
        None,
        "the fourth failure ends the retries"
    );

    // An external trigger clears the count: the next failure retries after 5 s.
    host.script_wakes([RunResult::Error("again".to_string())]);
    let before = Instant::now();
    world.notify("a new notification");
    assert_eq!(events.next().await, Event::Wake);
    assert_eq!(before.elapsed(), Duration::ZERO);
    assert!(matches!(events.next().await, Event::WakeFailed(_)));
    host.drain_on_wake.store(true, Ordering::SeqCst);
    assert_eq!(events.next().await, Event::Wake);
    assert_eq!(before.elapsed(), Duration::from_secs(5));
    drop(scheduler);
}

// Rule 13 and D7.
#[tokio::test(start_paused = true)]
async fn an_occupied_controller_is_checked_again_every_second() {
    let world = world().await;
    world.notify("pending");
    let admission = world.controller.begin_operation().expect("admitted");
    let (_scheduler, _host, mut events) = world.open();
    let start = Instant::now();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(events.try_next(), None, "the controller is occupied");
    drop(admission);
    assert_eq!(events.next().await, Event::Wake);
    assert_eq!(start.elapsed(), Duration::from_secs(3));
}

// Rule 15 and D6: the first wake check releases the restored inputs, whatever
// its result.
async fn restored_world(options: WorldOptions) -> support::World {
    world_with(WorldOptions {
        saved: vec![prompt("a")],
        ..options
    })
    .await
}

#[tokio::test]
async fn restored_inputs_run_after_a_wake_turn_that_ran() {
    let world = restored_world(WorldOptions::default()).await;
    world.notify("pending");
    let (_scheduler, _host, mut events) = world.open();
    assert_eq!(events.next().await, Event::Wake);
    assert_eq!(events.next().await, queued("a"));
}

#[tokio::test]
async fn restored_inputs_run_at_once_when_no_notification_is_pending() {
    let world = restored_world(WorldOptions::default()).await;
    let (_scheduler, _host, mut events) = world.open();
    assert_eq!(events.next().await, queued("a"));
    assert_eq!(events.try_next(), None, "no wake turn ran");
}

#[tokio::test]
async fn restored_inputs_run_when_the_token_budget_withholds_the_wake() {
    let world = restored_world(WorldOptions {
        exhausted: true,
        ..WorldOptions::default()
    })
    .await;
    world.notify("pending");
    let (_scheduler, _host, mut events) = world.open();
    assert_eq!(events.next().await, queued("a"));
    settle().await;
    assert_eq!(events.try_next(), None, "the wake was withheld, not run");
}

#[tokio::test]
async fn restored_inputs_run_when_the_wake_fails_before_it_starts() {
    let world = restored_world(WorldOptions::default()).await;
    world.notify("pending");
    let (scheduler, host, mut events) = world.open();
    host.script_wakes([RunResult::Error("no turn id".to_string())]);
    assert_eq!(events.next().await, Event::Wake);
    assert!(matches!(events.next().await, Event::WakeFailed(_)));
    assert_eq!(events.next().await, queued("a"));
    wait_idle(&scheduler).await;
}

#[tokio::test]
async fn restored_inputs_run_when_the_controller_is_occupied() {
    let world = restored_world(WorldOptions::default()).await;
    world.notify("pending");
    let _admission = world.controller.begin_operation().expect("admitted");
    let (_scheduler, _host, mut events) = world.open();
    assert_eq!(events.next().await, queued("a"));
}

// D1: the claim of an ACP prompt waits for the scheduler.
#[tokio::test]
async fn claim_when_idle_waits_for_the_running_item_and_the_waiting_items() {
    let world = world().await;
    let (scheduler, host, mut events) = world.open();
    host.hold_queued.store(true, Ordering::SeqCst);
    scheduler.enqueue(request("a")).expect("started");
    assert_eq!(events.next().await, queued("a"));
    scheduler.enqueue(request("b")).expect("queued");
    let waiting = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            scheduler
                .claim_when_idle(claim_request(ClaimKind::Turn), &CancellationToken::new())
                .await
        }
    });
    settle().await;
    assert!(!waiting.is_finished());
    host.release();
    assert_eq!(events.next().await, queued("b"));
    settle().await;
    assert!(!waiting.is_finished(), "an item still waits or runs");
    host.release();
    let claim = waiting.await.expect("task").expect("claimed");
    assert_eq!(claim.kind(), ClaimKind::Turn);
}

#[tokio::test]
async fn claim_when_idle_waits_for_a_wake_turn() {
    let world = world().await;
    let (scheduler, host, mut events) = world.open();
    host.hold_wake.store(true, Ordering::SeqCst);
    world.notify("pending");
    assert_eq!(events.next().await, Event::Wake);
    let waiting = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            scheduler
                .claim_when_idle(claim_request(ClaimKind::Turn), &CancellationToken::new())
                .await
        }
    });
    settle().await;
    assert!(!waiting.is_finished());
    host.release();
    waiting.await.expect("task").expect("claimed");
}

#[tokio::test]
async fn claim_when_idle_returns_when_cancelled_or_closed() {
    let world = world().await;
    let (scheduler, _host, _events) = world.open();
    let _busy = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    let cancel = CancellationToken::new();
    let cancelled = tokio::spawn({
        let scheduler = scheduler.clone();
        let cancel = cancel.clone();
        async move {
            scheduler
                .claim_when_idle(claim_request(ClaimKind::Turn), &cancel)
                .await
        }
    });
    let closed = tokio::spawn({
        let scheduler = scheduler.clone();
        async move {
            scheduler
                .claim_when_idle(claim_request(ClaimKind::Turn), &CancellationToken::new())
                .await
        }
    });
    settle().await;
    cancel.cancel();
    assert!(matches!(
        cancelled.await.expect("task"),
        Err(ScheduleError::Cancelled)
    ));
    scheduler.close();
    assert!(matches!(
        closed.await.expect("task"),
        Err(ScheduleError::Closed)
    ));
}

// The host hears about every state change.
#[tokio::test]
async fn the_host_and_the_watchers_hear_about_state_changes() {
    let world = world().await;
    let (scheduler, host, _events) = world.open();
    let mut changes = scheduler.changes();
    let before = host.changed.load(Ordering::SeqCst);
    let claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    changes.changed().await.expect("a change");
    assert!(host.changed.load(Ordering::SeqCst) > before);
    let seen = *changes.borrow_and_update();
    drop(claim);
    changes.changed().await.expect("a change");
    assert!(*changes.borrow() > seen);
}
