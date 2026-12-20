//! Body budgets shared by all `GET /v1/models` pages, and omitted catalog
//! entries summed across pages.
use super::{MAX_MODELS_BODY, http, response, trusted_test_client};
use tokio_util::sync::CancellationToken;

const FIRST_PAGE: &str = r#"{"data":[{"id":"fixture-a"}],"has_more":true,"last_id":"fixture-a"}"#;
const LAST_PAGE: &str = r#"{"data":[{"id":"fixture-b"}],"has_more":false}"#;

/// Serves two pages whose bodies add up to `total` bytes; the second page is
/// padded with JSON whitespace.
async fn two_pages(total: usize) -> http::Server {
    let padding = total - FIRST_PAGE.len() - LAST_PAGE.len();
    let last = format!("{LAST_PAGE}{}", " ".repeat(padding));
    http::spawn(move |incoming| {
        if incoming.target.contains("after_id=fixture-a") {
            response(200, &last)
        } else {
            response(200, FIRST_PAGE)
        }
    })
    .await
}

#[tokio::test]
async fn pages_that_fill_the_body_budget_exactly_are_accepted() {
    // The model-list bound and the catalog bound are both 8 MiB.
    assert_eq!(MAX_MODELS_BODY, crate::catalog::MAX_BODY);
    let server = two_pages(MAX_MODELS_BODY).await;
    let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
    assert_eq!(
        client.list_models(&CancellationToken::new()).await.unwrap(),
        ["fixture-a", "fixture-b"]
    );
    let catalog = client.catalog(&CancellationToken::new()).await.unwrap();
    let ids: Vec<_> = catalog.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["fixture-a", "fixture-b"]);
    assert_eq!(catalog.omitted, 0);
    assert_eq!(server.count(), 4);
}

#[tokio::test]
async fn pages_one_byte_over_the_shared_body_budget_are_rejected() {
    let server = two_pages(MAX_MODELS_BODY + 1).await;
    let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
    assert_eq!(
        client
            .list_models(&CancellationToken::new())
            .await
            .unwrap_err()
            .to_string(),
        format!("model list is larger than {MAX_MODELS_BODY} bytes")
    );
    assert_eq!(
        client
            .catalog(&CancellationToken::new())
            .await
            .unwrap_err()
            .to_string(),
        "model catalog exceeds response size limit"
    );
    assert_eq!(server.count(), 4);
}

#[tokio::test]
async fn catalog_omitted_count_is_the_sum_over_all_pages() {
    let server = http::spawn(|incoming| {
        if incoming.target.contains("after_id=fixture-a") {
            // Two rows without a usable id.
            response(
                200,
                r#"{"data":[{"display_name":"no id"},{"id":""},{"id":"fixture-b"}],"has_more":false}"#,
            )
        } else {
            response(
                200,
                r#"{"data":[{"id":"fixture-a"},{"display_name":"no id"}],"has_more":true,"last_id":"fixture-a"}"#,
            )
        }
    })
    .await;
    let client = trusted_test_client(&server.url, "fixture-key", "2026-10-21", "");
    let catalog = client.catalog(&CancellationToken::new()).await.unwrap();
    let ids: Vec<_> = catalog.models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["fixture-a", "fixture-b"]);
    assert_eq!(catalog.omitted, 3);
}
