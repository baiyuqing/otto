//! Cancellation: `cancel_item`, `cancel_all` and `cancel_all_or_nothing`.

use std::sync::atomic::Ordering;

use super::support::{PERSIST_FAILS, PERSIST_OK, PERSIST_UNKNOWN, request, world};
use super::{ClaimKind, Discard, Event, claim_request, journal_ids, queued, wait_idle};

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
async fn cancel_all_or_nothing_changes_nothing_when_the_journal_cannot_be_cleared() {
    let world = world().await;
    let (scheduler, _host, mut events) = world.open();
    let claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    scheduler.enqueue(request("a")).expect("queued");
    scheduler.enqueue(request("b")).expect("queued");

    world.persist.store(PERSIST_FAILS, Ordering::SeqCst);
    let failed = scheduler
        .cancel_all_or_nothing()
        .expect_err("the write fails");
    assert!(!failed.commit_unknown());
    assert!(
        !claim.cancel_token().is_cancelled(),
        "the running turn is not cancelled"
    );
    assert_eq!(scheduler.snapshot().waiting, ["a", "b"]);
    assert_eq!(journal_ids(&world), ["a", "b"]);
    assert_eq!(events.try_next(), None);

    world.persist.store(PERSIST_UNKNOWN, Ordering::SeqCst);
    let unknown = scheduler
        .cancel_all_or_nothing()
        .expect_err("the outcome is unknown");
    assert!(unknown.commit_unknown());
    assert!(!claim.cancel_token().is_cancelled());
    assert_eq!(scheduler.snapshot().waiting, ["a", "b"]);

    world.persist.store(PERSIST_OK, Ordering::SeqCst);
    assert_eq!(scheduler.cancel_all_or_nothing(), Ok(2));
    assert!(
        claim.cancel_token().is_cancelled(),
        "a cleared journal cancels the running turn"
    );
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
