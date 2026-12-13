//! `GET /v1/models` pagination and non-retried server statuses.
use super::{http, request, response, trusted_test_client};
use otto_core::provider::{Provider, StreamEvent};
use tokio_util::sync::CancellationToken;

fn models_client(url: &str) -> super::Client {
    trusted_test_client(url, "fixture-key", "2026-10-21", "")
}

#[tokio::test]
async fn model_list_follows_has_more_with_after_id() {
    let server = http::spawn(|incoming| {
        if incoming.target.contains("after_id=fixture-b") {
            response(
                200,
                r#"{"data":[{"id":"fixture-c"},{"id":"fixture-a"}],"has_more":false,"last_id":"fixture-a"}"#,
            )
        } else {
            response(
                200,
                r#"{"data":[{"id":"fixture-z"},{"id":"fixture-b"}],"has_more":true,"first_id":"fixture-z","last_id":"fixture-b"}"#,
            )
        }
    })
    .await;
    let client = models_client(&server.url);
    assert_eq!(
        client.list_models(&CancellationToken::new()).await.unwrap(),
        ["fixture-a", "fixture-b", "fixture-c", "fixture-z"]
    );
    let catalog = client.catalog(&CancellationToken::new()).await.unwrap();
    let ids: Vec<_> = catalog.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["fixture-a", "fixture-b", "fixture-c", "fixture-z"]);
    let targets: Vec<_> = server.requests().into_iter().map(|r| r.target).collect();
    assert_eq!(targets.len(), 4);
    assert_eq!(targets[0], "/v1/models?limit=1000");
    assert_eq!(targets[1], "/v1/models?limit=1000&after_id=fixture-b");
}

#[tokio::test]
async fn model_list_cursor_falls_back_to_last_data_id_and_is_url_encoded() {
    let server = http::spawn(|incoming| {
        if incoming.target.contains("after_id=") {
            assert!(
                incoming.target.ends_with("after_id=a%26b%3Dc+d"),
                "{}",
                incoming.target
            );
            response(200, r#"{"data":[{"id":"fixture-next"}]}"#)
        } else {
            response(200, r#"{"data":[{"id":"a&b=c d"}],"has_more":true}"#)
        }
    })
    .await;
    assert_eq!(
        models_client(&server.url)
            .list_models(&CancellationToken::new())
            .await
            .unwrap(),
        ["a&b=c d", "fixture-next"]
    );
}

#[tokio::test]
async fn model_list_without_has_more_is_one_request() {
    let server = http::spawn(|_| response(200, r#"{"data":[{"id":"fixture-a"}]}"#)).await;
    let client = models_client(&server.url);
    assert_eq!(
        client.list_models(&CancellationToken::new()).await.unwrap(),
        ["fixture-a"]
    );
    assert_eq!(server.count(), 1);
    client.catalog(&CancellationToken::new()).await.unwrap();
    assert_eq!(server.count(), 2);
}

#[tokio::test]
async fn model_list_pagination_without_progress_is_an_error() {
    // Repeated cursor: the endpoint keeps answering the same page.
    let server = http::spawn(|_| {
        response(
            200,
            r#"{"data":[{"id":"fixture-a"}],"has_more":true,"last_id":"fixture-a"}"#,
        )
    })
    .await;
    let client = models_client(&server.url);
    let error = client
        .list_models(&CancellationToken::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("no progress"), "{error}");
    assert_eq!(server.count(), 2);
    let error = client
        .catalog(&CancellationToken::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("no progress"), "{error}");

    // Empty page that still claims more.
    let server = http::spawn(|_| response(200, r#"{"data":[],"has_more":true}"#)).await;
    let error = models_client(&server.url)
        .list_models(&CancellationToken::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("no progress"), "{error}");
    assert_eq!(server.count(), 1);
}

#[tokio::test]
async fn model_list_page_count_is_bounded() {
    let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits = counter.clone();
    let server = http::spawn(move |_| {
        let n = hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        response(
            200,
            &format!(r#"{{"data":[{{"id":"fixture-{n}"}}],"has_more":true}}"#),
        )
    })
    .await;
    let error = models_client(&server.url)
        .list_models(&CancellationToken::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("more pages"), "{error}");
    assert_eq!(server.count(), super::MAX_MODEL_PAGES);
}

#[tokio::test]
async fn model_list_page_errors_and_secret_ids_apply_across_pages() {
    let server = http::spawn(|incoming| {
        if incoming.target.contains("after_id=") {
            response(500, "upstream failed")
        } else {
            response(
                200,
                r#"{"data":[{"id":"fixture-a"},{"id":"leak-fixture-key"}],"has_more":true,"last_id":"leak-fixture-key"}"#,
            )
        }
    })
    .await;
    let error = models_client(&server.url)
        .list_models(&CancellationToken::new())
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("HTTP 500"), "{error}");
    let server = http::spawn(|incoming| {
        if incoming.target.contains("after_id=") {
            response(200, r#"{"data":[{"id":"fixture-b"}]}"#)
        } else {
            response(
                200,
                r#"{"data":[{"id":"fixture-a"},{"id":"leak-fixture-key"}],"has_more":true,"last_id":"leak-fixture-key"}"#,
            )
        }
    })
    .await;
    let client = models_client(&server.url);
    assert_eq!(
        client.list_models(&CancellationToken::new()).await.unwrap(),
        ["fixture-a", "fixture-b"]
    );
    let catalog = client.catalog(&CancellationToken::new()).await.unwrap();
    assert_eq!(catalog.models.len(), 2);
}

#[tokio::test]
async fn other_server_errors_are_not_retried() {
    for status in [500, 502, 504] {
        let server = http::spawn(move |_| response(status, "fixture failure")).await;
        let mut retries = 0;
        let settlement = models_client(&server.url)
            .complete(
                &request(),
                &mut |event| {
                    if matches!(event, StreamEvent::Retry { .. }) {
                        retries += 1;
                    }
                },
                &CancellationToken::new(),
            )
            .await;
        assert!(settlement.result.is_err());
        assert_eq!(settlement.attempts, 1, "HTTP {status}");
        assert_eq!(retries, 0);
        assert_eq!(server.count(), 1);
    }
}
