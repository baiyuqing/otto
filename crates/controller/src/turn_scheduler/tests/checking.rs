//! The snapshot reports a wake check in progress.

use std::sync::mpsc;
use std::time::Duration;

use otto_core::mailbox::PersistError;

use super::support::world;
use super::{ClaimKind, ScheduleError, claim_request, wait_for};

/// The driver reads the notification mailbox during a wake check. A producer
/// blocked inside the mailbox's persistence hook holds the mailbox lock, so
/// the driver stays in the check until the hook returns. That holds the check
/// open without a test-only hook in the scheduler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_snapshot_reports_a_wake_check_in_progress_and_a_claim_is_busy() {
    let world = world().await;
    let (entered_sender, entered) = mpsc::channel::<()>();
    let (release, released) = mpsc::channel::<()>();
    let released = std::sync::Mutex::new(released);
    world
        .tasks
        .notifications_inbox()
        .set_persist(Box::new(move |_| {
            let _ = entered_sender.send(());
            let _ = released.lock().unwrap().recv();
            // The producer's notification is not stored, so no wake turn runs.
            Err(PersistError::before("test"))
        }));
    let (scheduler, _host, _events) = world.open();
    let claim = scheduler
        .claim(claim_request(ClaimKind::Turn))
        .expect("idle");
    assert!(!scheduler.snapshot().checking);

    let producer = {
        let tasks = std::sync::Arc::clone(&world.tasks);
        std::thread::spawn(move || {
            tasks
                .notifications()
                .push(otto_core::inbox::Notification::default());
        })
    };
    entered
        .recv_timeout(Duration::from_secs(10))
        .expect("the producer holds the mailbox");
    // Ending the claim starts the wake check. Its mailbox read blocks.
    drop(claim);
    let mut observed = false;
    for _ in 0..2000 {
        let snapshot = scheduler.snapshot();
        if snapshot.checking {
            assert!(snapshot.running.is_none());
            observed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(observed, "the snapshot never reported the wake check");
    assert!(matches!(
        scheduler.claim(claim_request(ClaimKind::Turn)),
        Err(ScheduleError::Busy)
    ));

    release.send(()).expect("the hook waits");
    producer.join().expect("the producer ends");
    wait_for(&scheduler, |snapshot| !snapshot.checking).await;
    assert!(scheduler.claim(claim_request(ClaimKind::Turn)).is_ok());
}
