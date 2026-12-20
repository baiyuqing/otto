//! Tests for turn cancellation, image-turn validation, the SSE frame size
//! limit and the steering list.

use super::*;

/// `POST /v1/sessions/{id}/turns/{turn_id}/cancel` answers `202` with no
/// body; a queued turn whose durable entry cannot be removed is
/// `503 queue_not_persisted` and must reach the caller.
#[tokio::test]
async fn cancel_turn_posts_the_cancel_route_and_reports_a_queue_error() {
    let (client, seen, _dir) = stub(|_, target| {
        if target.contains("/turns/stuck/") {
            json_body(
                StatusCode::SERVICE_UNAVAILABLE,
                r#"{"error":{"code":"queue_not_persisted","message":"queue write failed"}}"#,
            )
        } else {
            Response::builder()
                .status(StatusCode::ACCEPTED)
                .body(Body::empty())
                .unwrap()
        }
    });
    client.cancel_turn("s1", "t1").await.unwrap();
    assert_eq!(
        request(&seen, 0),
        ("POST /v1/sessions/s1/turns/t1/cancel".into(), Value::Null)
    );
    let error = client.cancel_turn("s1", "stuck").await.unwrap_err();
    assert!(
        matches!(&error, Error::Http { status: 503, code, message }
            if code == "queue_not_persisted" && message == "queue write failed"),
        "{error}"
    );
    assert_eq!(
        request(&seen, 1).0,
        "POST /v1/sessions/s1/turns/stuck/cancel"
    );
}

/// A block that is not an image, or an image whose bytes do not match its
/// MIME type, is refused before any request: each condition alone is enough.
#[tokio::test]
async fn image_turn_refuses_a_non_image_block_and_a_malformed_image_without_sending() {
    let (client, seen, _dir) = stub(|_, _| sse("t1", ""));
    // A text block passes its own validation; only its type is wrong.
    let text = Block::text("not an image");
    assert!(text.validate().is_ok());
    // An image block whose data ("ABC") has no PNG signature.
    let malformed = Block::image("QUJD", "image/png");
    for (label, block) in [("text", text), ("malformed", malformed)] {
        let error = match client.start_image_turn("s1", "look", &[block]).await {
            Ok(stream) => panic!("{label}: started turn {}", stream.turn_id),
            Err(error) => error,
        };
        assert!(
            matches!(&error, Error::Http { status: 400, code, message }
                if code == "invalid_images" && message == "Expected one to four valid images"),
            "{label}: {error}"
        );
    }
    assert!(seen.lock().unwrap().is_empty());
}

/// The crate documents 64 MiB (67,108,864 bytes) as the largest SSE frame
/// it accepts from serve. A frame whose `data` is exactly that size decodes;
/// one byte more is refused. The body arrives as one chunk through the
/// in-process router.
#[tokio::test]
async fn turn_stream_accepts_a_64_mib_frame_and_refuses_one_byte_more() {
    const DOCUMENTED_LIMIT: usize = 67_108_864;
    const HEAD: &str = r#"{"type":"text_delta","text":""#;
    const TAIL: &str = r#""}"#;
    for (data_bytes, accepted) in [(DOCUMENTED_LIMIT, true), (DOCUMENTED_LIMIT + 1, false)] {
        let text_bytes = data_bytes - HEAD.len() - TAIL.len();
        let mut frame = String::with_capacity(data_bytes + 32);
        frame.push_str("event: text_delta\ndata: ");
        frame.push_str(HEAD);
        frame.push_str(&"a".repeat(text_bytes));
        frame.push_str(TAIL);
        frame.push_str("\n\n");
        let frame = Bytes::from(frame);
        let client = Client::in_process(Router::new().fallback(move || {
            let frame = frame.clone();
            async move { Response::new(Body::from(frame)) }
        }));
        let mut stream = client.turn_events("s1", "t1", None).await.unwrap();
        let next = stream.next().await;
        if accepted {
            let event = next.unwrap().expect("a frame at the limit decodes");
            assert_eq!(event.event_type, "text_delta");
            assert_eq!(event.text.len(), text_bytes);
            assert!(stream.next().await.unwrap().is_none());
        } else {
            let error = next.expect_err("a frame over the limit is refused");
            assert!(
                matches!(&error, Error::Unreachable(text) if text == "sse event exceeds 67108864 bytes"),
                "{error}"
            );
        }
    }
}

/// `GET /v1/sessions/{id}/tasks/steer` returns the active run's steering
/// items as a JSON array.
#[tokio::test]
async fn steering_messages_reads_the_session_steering_list() {
    let (client, seen, _dir) = stub(|_, target| match target {
        "/v1/sessions/s1/tasks/steer" => json_body(
            StatusCode::OK,
            concat!(
                r#"[{"id":1,"text":"check the logs","status":"delivered","input_id":"steer:t1:1"},"#,
                r#"{"id":2,"text":"stop after the tests","status":"queued"}]"#
            ),
        ),
        _ => json_body(
            StatusCode::CONFLICT,
            r#"{"error":{"code":"task_steer_failed","message":"no active run"}}"#,
        ),
    });
    let messages = client.steering_messages("s1").await.unwrap();
    assert_eq!(request(&seen, 0).0, "GET /v1/sessions/s1/tasks/steer");
    assert_eq!(
        messages,
        [
            otto_agent::steering::Message {
                id: 1,
                text: "check the logs".into(),
                status: otto_agent::steering::Status::Delivered,
                input_id: "steer:t1:1".into(),
                input_provenance: None,
            },
            otto_agent::steering::Message {
                id: 2,
                text: "stop after the tests".into(),
                status: otto_agent::steering::Status::Queued,
                input_id: String::new(),
                input_provenance: None,
            },
        ]
    );
    let error = client.steering_messages("idle").await.unwrap_err();
    assert!(
        matches!(&error, Error::Http { status: 409, code, .. } if code == "task_steer_failed"),
        "{error}"
    );
}
