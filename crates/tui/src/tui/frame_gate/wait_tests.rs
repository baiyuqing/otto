//! Tests for `wait_for_frame` on the paused tokio clock: it stays pending
//! without a deadline and until a deadline in the future.

use super::{FRAME_INTERVAL, wait_for_frame};
use std::time::{Duration, Instant};

#[tokio::test(start_paused = true)]
async fn without_a_pending_frame_the_wait_never_completes() {
    let waited = tokio::time::timeout(Duration::from_secs(60), wait_for_frame(None)).await;
    assert!(waited.is_err(), "wait_for_frame(None) completed");
}

#[tokio::test(start_paused = true)]
async fn a_pending_frame_does_not_complete_before_its_deadline() {
    let deadline = Instant::now() + Duration::from_secs(3600);
    let waited =
        tokio::time::timeout(Duration::from_secs(60), wait_for_frame(Some(deadline))).await;
    assert!(
        waited.is_err(),
        "the wait completed 3540 s before its deadline"
    );
}

#[tokio::test(start_paused = true)]
async fn a_pending_frame_completes_once_its_deadline_passes() {
    let deadline = Instant::now() + FRAME_INTERVAL;
    let waited = tokio::time::timeout(Duration::from_secs(1), wait_for_frame(Some(deadline))).await;
    assert!(
        waited.is_ok(),
        "the wait did not complete 16 ms after the deadline"
    );
}
