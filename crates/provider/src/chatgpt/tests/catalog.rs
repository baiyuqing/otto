//! Tests for the model catalog and its cache.

use super::*;

#[tokio::test]
async fn catalog_uses_subscription_auth_and_official_models_shape() {
    let server = testserver::spawn(|_| {
        testserver::json_response(concat!(
            r#"{"models":[{"slug":"fixture-text","visibility":"list","input_modalities":["text"],"#,
            r#""supported_in_api":false,"description":"catalog-access-secret"}]}"#
        ))
    })
    .await;
    let client = trusted_test_client(
        &server.url,
        static_tokens("catalog-access-secret"),
        "catalog-account-secret",
    );
    let catalog = client.catalog(&CancellationToken::new()).await.unwrap();
    assert_eq!(catalog.models[0].id, "fixture-text");
    assert_eq!(catalog.models[0].metadata["description"], "[REDACTED]");
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].target, "/models?client_version=0.177.1");
    assert_eq!(
        requests[0].header("authorization"),
        "Bearer catalog-access-secret"
    );
    assert_eq!(
        requests[0].header("chatgpt-account-id"),
        "catalog-account-secret"
    );
}

#[tokio::test]
async fn discovery_refreshes_a_fresh_previous_version_cache() {
    let server = testserver::spawn(|req| {
        if req.target == "/models?client_version=0.174.0" {
            testserver::json_response(r#"{"models":[{"slug":"fixture-old"}]}"#)
        } else {
            testserver::json_response(r#"{"models":[{"slug":"fixture-new","visibility":"list","input_modalities":["text"]}]}"#)
        }
    }).await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("models.json");
    let client = trusted_test_client(&server.url, static_tokens("access"), "account")
        .with_catalog_cache(path.clone());
    let (base, _) = client.http.as_ref().expect("authorized fixture");
    let old_identity = crate::catalog_cache::identity(base.as_str(), "account", "0.174.0");
    let old_catalog = serde_json::from_value(
        serde_json::json!({"models":[{"id":"fixture-old","metadata":{}}],"omitted":0}),
    )
    .unwrap();
    crate::catalog_cache::store(&path, old_identity.clone(), &old_catalog);
    assert!(crate::catalog_cache::load(&path, &old_identity).is_some());
    for _ in 0..2 {
        let catalog = client.catalog(&CancellationToken::new()).await.unwrap();
        assert_eq!(catalog.models[0].id, "fixture-new");
    }
    assert_eq!(
        server.count(),
        1,
        "replace the old catalog once, then reuse the new one"
    );
}

#[tokio::test]
async fn catalog_cache_survives_client_restart_and_rejects_stale_or_other_accounts() {
    let server =
        testserver::spawn(|_| testserver::json_response(r#"{"models":[{"slug":"fixture-text"}]}"#))
            .await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("cache/models.json");
    let client = |account: &str| {
        trusted_test_client(&server.url, static_tokens("access"), account)
            .with_catalog_cache(path.clone())
    };
    assert_eq!(
        client("account-a")
            .catalog(&CancellationToken::new())
            .await
            .unwrap()
            .models[0]
            .id,
        "fixture-text"
    );
    assert_eq!(server.count(), 1);
    client("account-a")
        .catalog(&CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(server.count(), 1, "fresh JSON cache should skip HTTP");

    let mut entry: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    entry["fetched_at"] = 0.into();
    std::fs::write(&path, serde_json::to_vec(&entry).unwrap()).unwrap();
    client("account-a")
        .catalog(&CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(server.count(), 2, "expired JSON should refresh");

    client("account-b")
        .catalog(&CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(server.count(), 3, "another account must refresh");
}

#[tokio::test]
async fn empty_catalog_is_not_persisted_and_rejection_invalidates_cache() {
    let empty = testserver::spawn(|_| testserver::json_response(r#"{"models":[]}"#)).await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("cache/models.json");
    let client = trusted_test_client(&empty.url, static_tokens("access"), "account")
        .with_catalog_cache(path.clone());
    client.catalog(&CancellationToken::new()).await.unwrap();
    client.catalog(&CancellationToken::new()).await.unwrap();
    assert_eq!(empty.count(), 2);
    assert!(!path.exists());

    let server = testserver::spawn(|request| {
        if request.target.starts_with("/models") {
            testserver::json_response(r#"{"models":[{"slug":"fixture-text"}]}"#)
        } else {
            testserver::status_response(404, "unavailable")
        }
    })
    .await;
    let client = trusted_test_client(&server.url, static_tokens("access"), "account")
        .with_catalog_cache(path.clone());
    client.catalog(&CancellationToken::new()).await.unwrap();
    assert!(path.exists());
    client
        .complete(&model_request(), &mut |_| {}, &CancellationToken::new())
        .await;
    assert!(!path.exists(), "rejected model should invalidate cache");
}

#[tokio::test]
async fn catalog_missing_auth_and_pre_cancel_are_safe() {
    let client = trusted_test_client("http://127.0.0.1:1", static_tokens(""), "acct");
    assert!(
        client
            .catalog(&CancellationToken::new())
            .await
            .unwrap_err()
            .to_string()
            .contains("otto login")
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(matches!(
        client.catalog(&cancel).await,
        Err(ProviderError::Cancelled)
    ));
}

/// An empty account id stops catalog discovery before any request, even with
/// a usable access token.
#[tokio::test]
async fn catalog_with_an_empty_account_id_sends_no_request() {
    let server =
        testserver::spawn(|_| testserver::json_response(r#"{"models":[{"slug":"fixture-text"}]}"#))
            .await;
    let client = trusted_test_client(&server.url, static_tokens("token"), "");
    assert_eq!(
        client
            .catalog(&CancellationToken::new())
            .await
            .unwrap_err()
            .to_string(),
        "chatgpt authorization failed; run 'otto login'"
    );
    assert_eq!(server.count(), 0);
}
