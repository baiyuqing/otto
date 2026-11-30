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

const STEP: &str = r#"{"run":"run","step":"s","kind":"agent","status":"failed","attempt":2,
    "prompt":"p","prompt_truncated":false,"result":"","result_truncated":true,
    "source":{"run_id":"old","step_id":"s","attempt":null},
    "attempts":[{"attempt":2,"status":"failed","started_at":"2026-01-01T00:00:00Z",
    "finished_at":null,"elapsed_secs":null,"error":"boom"}],"attempts_truncated":false,
    "approval":{"id":"r","status":"pending","prompt":"ok?","prompt_truncated":false,
    "created_at":"2026-01-01T00:00:00Z","responded_at":null},
    "events":[{"seq":3,"occurred_at":"2026-01-01T00:00:00Z","kind":"step_failed",
    "step_id":"s","status":"failed"}],"events_truncated":false}"#;

const EVENTS: &str = r#"{"events":[{"seq":3,"occurred_at":"2026-01-01T00:00:00Z",
    "kind":"run_failed","step_id":"","status":"failed"}],"next_after":3,"more":true}"#;

#[tokio::test]
async fn step_decodes_detail_and_maps_only_step_not_found_to_none() {
    let (client, seen, _dir) = stub(|_, path| {
        if path.contains("/gone") {
            json_body(
                StatusCode::NOT_FOUND,
                r#"{"error":{"code":"workflow_step_not_found","message":"no"}}"#,
            )
        } else if path.contains("/other-404") {
            json_body(
                StatusCode::NOT_FOUND,
                r#"{"error":{"code":"workflow_run_not_found","message":"no"}}"#,
            )
        } else if path.contains("/broken") {
            json_body(
                StatusCode::SERVICE_UNAVAILABLE,
                r#"{"error":{"code":"workflow_observer_unavailable","message":"retry"}}"#,
            )
        } else {
            json_body(StatusCode::OK, STEP)
        }
    });
    let detail = client
        .workflow_observer_step(Some("/work"), "run", "s")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail.attempt, 2);
    assert!(detail.result_truncated);
    assert_eq!(detail.source.unwrap().run_id, "old");
    assert_eq!(detail.attempts[0].error, "boom");
    assert_eq!(detail.approval.unwrap().status, "pending");
    assert_eq!(detail.events[0].seq, 3);
    assert_eq!(
        request(&seen, 0).0,
        "GET /v1/observer/workflows/run/steps/s?workspace=%2Fwork"
    );
    assert!(
        client
            .workflow_observer_step(None, "run", "gone")
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        client
            .workflow_observer_step(None, "run", "other-404")
            .await,
        Err(Error::Http { status: 404, .. })
    ));
    assert!(matches!(
        client.workflow_observer_step(None, "run", "broken").await,
        Err(Error::Http { status: 503, .. })
    ));
}

#[tokio::test]
async fn step_and_event_ids_reach_the_server_as_single_path_segments() {
    let (client, seen, _dir) = stub(|_, path| {
        if path.contains("/events") {
            json_body(StatusCode::OK, EVENTS)
        } else {
            json_body(StatusCode::OK, STEP)
        }
    });
    client
        .workflow_observer_step(None, "a/../b", "x/../y")
        .await
        .unwrap();
    assert_eq!(
        request(&seen, 0).0,
        "GET /v1/observer/workflows/a%2F..%2Fb/steps/x%2F..%2Fy"
    );
    client
        .workflow_observer_events(None, "a/../b", 0, None)
        .await
        .unwrap();
    assert_eq!(
        request(&seen, 1).0,
        "GET /v1/observer/workflows/a%2F..%2Fb/events?after=0"
    );
    // Segments that URL parsing would resolve never leave the client.
    for id in ["", ".", ".."] {
        assert!(
            client
                .workflow_observer_step(None, id, "s")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            client
                .workflow_observer_step(None, "run", id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            client
                .workflow_observer_events(None, id, 0, None)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn events_encode_query_decode_the_page_and_map_run_not_found_to_none() {
    let (client, seen, _dir) = stub(|_, path| {
        if path.contains("/gone/") {
            json_body(
                StatusCode::NOT_FOUND,
                r#"{"error":{"code":"workflow_run_not_found","message":"no"}}"#,
            )
        } else if path.contains("/bad/") {
            json_body(
                StatusCode::BAD_REQUEST,
                r#"{"error":{"code":"invalid_limit","message":"no"}}"#,
            )
        } else {
            json_body(StatusCode::OK, EVENTS)
        }
    });
    let page = client
        .workflow_observer_events(Some("/work"), "run", 2, Some(5))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((page.next_after, page.more), (3, true));
    assert_eq!(page.events[0].kind, "run_failed");
    assert_eq!(
        request(&seen, 0).0,
        "GET /v1/observer/workflows/run/events?after=2&workspace=%2Fwork&limit=5"
    );
    assert!(
        client
            .workflow_observer_events(None, "gone", 0, None)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        client
            .workflow_observer_events(None, "bad", 0, Some(0))
            .await,
        Err(Error::Http { status: 400, .. })
    ));
}

const TRANSCRIPT: &str = r#"{"run":"run","step":"s","attempt":2,"state":"available",
    "entries":[{"kind":"tool","text":"","tool_name":"read","tool_args":"{}",
    "tool_output":"ok","tool_done":true,"tool_error":false}],"truncated":true}"#;

#[tokio::test]
async fn transcript_encodes_ids_and_attempt_and_maps_both_404_codes_to_none() {
    let (client, seen, _dir) = stub(|_, path| {
        for (needle, code) in [
            ("/no-step/", "workflow_step_not_found"),
            ("/no-attempt/", "workflow_attempt_not_found"),
            ("/other-404/", "not_found"),
        ] {
            if path.contains(needle) {
                return json_body(
                    StatusCode::NOT_FOUND,
                    &format!(r#"{{"error":{{"code":"{code}","message":"no"}}}}"#),
                );
            }
        }
        json_body(StatusCode::OK, TRANSCRIPT)
    });
    let found = client
        .workflow_observer_transcript(Some("/work"), "a/../b", "x/../y", Some(2))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(found.attempt, 2);
    assert!(found.truncated);
    assert_eq!(found.entries[0].tool_output, "ok");
    assert_eq!(
        request(&seen, 0).0,
        "GET /v1/observer/workflows/a%2F..%2Fb/steps/x%2F..%2Fy/transcript?workspace=%2Fwork&attempt=2"
    );
    client
        .workflow_observer_transcript(None, "run", "s", None)
        .await
        .unwrap();
    assert_eq!(
        request(&seen, 1).0,
        "GET /v1/observer/workflows/run/steps/s/transcript"
    );
    for step in ["no-step", "no-attempt"] {
        assert!(
            client
                .workflow_observer_transcript(None, step, "s", None)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert!(matches!(
        client
            .workflow_observer_transcript(None, "other-404", "s", None)
            .await,
        Err(Error::Http { status: 404, .. })
    ));
    for id in ["", ".", ".."] {
        assert!(
            client
                .workflow_observer_transcript(None, id, "s", None)
                .await
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(
        seen.lock().unwrap().len(),
        5,
        "unaddressable ids send nothing"
    );
}
