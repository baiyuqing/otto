//! Typed workflow reads use static session routes and encode selection safely.
use super::*;

#[tokio::test]
async fn workflow_observer_encodes_selection_and_preserves_persisted_status() {
    let (client, seen, _dir) = stub(|_, _| {
        json_body(
            StatusCode::OK,
            r#"{"runs":[{"id":"run","workflow":"review","status":"canceling"}],"selected":null}"#,
        )
    });
    let snapshot = client
        .workflow_observer("s1", Some("a&selected=b /?"))
        .await
        .unwrap();
    assert_eq!(snapshot.runs[0].status, "canceling");
    assert_eq!(
        request(&seen, 0).0,
        "GET /v1/sessions/s1/workflows/observer?selected=a%26selected%3Db+%2F%3F"
    );
    client.workflow_observer("s1", None).await.unwrap();
    assert_eq!(
        request(&seen, 1).0,
        "GET /v1/sessions/s1/workflows/observer"
    );
}

#[tokio::test]
async fn workflow_activity_decodes_counts_and_does_not_swallow_read_errors() {
    let (client, seen, _dir) = stub(|_, path| {
        if path.contains("broken") {
            json_body(
                StatusCode::SERVICE_UNAVAILABLE,
                r#"{"error":{"code":"workflow_observer_unavailable","message":"retry"}}"#,
            )
        } else {
            json_body(StatusCode::OK, r#"{"running":3,"waiting":2}"#)
        }
    });
    let activity = client.workflow_activity("s1").await.unwrap();
    assert_eq!((activity.running, activity.waiting), (3, 2));
    assert_eq!(
        request(&seen, 0).0,
        "GET /v1/sessions/s1/workflows/activity"
    );
    assert!(matches!(
        client.workflow_activity("broken").await,
        Err(Error::Http { status: 503, .. })
    ));
    assert!(matches!(
        client.workflow_observer("broken", None).await,
        Err(Error::Http { status: 503, .. })
    ));
}
