use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test]
async fn cache_rejection_is_visible_without_an_uncached_retry() {
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let server = http::spawn(move |_| {
        observed.fetch_add(1, Ordering::SeqCst);
        response(400, r#"{"error":{"message":"unsupported cache_control"}}"#)
    })
    .await;
    let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
    let settled = client
        .complete(&request(), &mut |_| {}, &CancellationToken::new())
        .await;
    assert!(settled.result.is_err());
    assert_eq!(settled.attempts, 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
