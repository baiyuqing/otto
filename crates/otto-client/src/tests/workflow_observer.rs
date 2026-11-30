//! Typed workflow observer reads use static routes and encode run ids safely.
use super::*;

const LIST: &str = r#"{"runs":[{"id":"run","workflow":"review","status":"canceling",
    "created_at":"2026-01-01T00:00:00Z","elapsed_secs":7}],"running":3,"waiting":2,
    "truncated":true}"#;

const DETAIL: &str = r#"{"summary":{"id":"run","workflow":"review","status":"failed",
    "created_at":"2026-01-01T00:00:00Z","elapsed_secs":9},"model":"m",
    "forked_from_run_id":null,"input":"in","input_truncated":false,
    "steps":[{"id":"s","kind":"approval","needs":[],"agent":"","status":"waiting",
    "attempt":0,"error":"","started_at":"2026-01-01T00:00:00Z","finished_at":null,
    "elapsed_secs":4,"reused":true}]}"#;

#[tokio::test]
async fn runs_encode_query_and_preserve_persisted_status_and_counts() {
    let (client, seen, _dir) = stub(|_, _| json_body(StatusCode::OK, LIST));
    let list = client
        .workflow_observer_runs(Some("/work/a&b c"), Some(5))
        .await
        .unwrap();
    assert_eq!(list.runs[0].status, "canceling");
    assert_eq!(list.runs[0].elapsed_secs, 7);
    assert_eq!((list.running, list.waiting, list.truncated), (3, 2, true));
    assert_eq!(
        request(&seen, 0).0,
        "GET /v1/observer/workflows?workspace=%2Fwork%2Fa%26b+c&limit=5"
    );
    client.workflow_observer_runs(None, None).await.unwrap();
    assert_eq!(request(&seen, 1).0, "GET /v1/observer/workflows");
}

#[tokio::test]
async fn run_decodes_detail_and_maps_only_run_not_found_to_none() {
    let (client, seen, _dir) = stub(|_, path| {
        if path.contains("/gone") {
            json_body(
                StatusCode::NOT_FOUND,
                r#"{"error":{"code":"workflow_run_not_found","message":"no"}}"#,
            )
        } else if path.contains("/other-404") {
            json_body(
                StatusCode::NOT_FOUND,
                r#"{"error":{"code":"not_found","message":"no"}}"#,
            )
        } else if path.contains("/broken") {
            json_body(
                StatusCode::SERVICE_UNAVAILABLE,
                r#"{"error":{"code":"workflow_observer_unavailable","message":"retry"}}"#,
            )
        } else {
            json_body(StatusCode::OK, DETAIL)
        }
    });
    let detail = client
        .workflow_observer_run(Some("/work"), "run")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.summary.status, "failed");
    assert_eq!(detail.steps[0].kind, "approval");
    assert_eq!(detail.steps[0].elapsed_secs, Some(4));
    assert!(detail.steps[0].reused);
    assert_eq!(
        request(&seen, 0).0,
        "GET /v1/observer/workflows/run?workspace=%2Fwork"
    );
    assert!(
        client
            .workflow_observer_run(None, "gone")
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        client.workflow_observer_run(None, "other-404").await,
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        client.workflow_observer_run(None, "broken").await,
        Err(Error::Http { status: 503, .. })
    ));
}

#[tokio::test]
async fn run_id_reaches_the_server_as_one_path_segment() {
    let (client, seen, _dir) = stub(|_, _| json_body(StatusCode::OK, DETAIL));
    for (index, id) in ["a/../b", "x?y=1#z", "50%", "a b"].into_iter().enumerate() {
        client.workflow_observer_run(None, id).await.unwrap();
        let line = request(&seen, index).0;
        let path = line.strip_prefix("GET ").unwrap();
        let segment = path.strip_prefix("/v1/observer/workflows/").unwrap();
        assert!(!segment.contains(['/', '?', '#']), "{line}");
        assert!(!path.contains('?'), "{line}");
    }
    assert_eq!(request(&seen, 0).0, "GET /v1/observer/workflows/a%2F..%2Fb");
    // Segments that URL parsing would resolve never leave the client.
    for id in ["", ".", ".."] {
        assert!(
            client
                .workflow_observer_run(None, id)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(seen.lock().unwrap().len(), 4);
}
