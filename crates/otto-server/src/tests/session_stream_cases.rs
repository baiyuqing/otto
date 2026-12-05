//! The session stream routes: `GET` and `HEAD /v1/streams/sessions/{id}`.

use super::event_log_cases::{
    events_directory, events_of, gated_ownership, options, run_streamed_turn,
};
use super::*;
use crate::authorization::{OperationId, Principal};
use crate::session_event_log::StreamLimits;
use std::sync::atomic::AtomicBool;

/// The offset of an empty log.
const FIRST: &str = "0000000000000001_0000000000000000";

fn path(id: &str) -> String {
    format!("/v1/streams/sessions/{id}")
}

async fn get(harness: &Harness, id: &str, query: &str) -> Reply {
    harness
        .send("GET", &format!("{}{query}", path(id)), None)
        .await
}

/// The JSON array of a `200` reply.
fn messages(reply: &Reply) -> Vec<Value> {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.json().as_array().expect("an array").clone()
}

/// The records of a turn as the turn's own event route returns them.
fn frame_messages(frames: &[Frame]) -> Vec<Value> {
    frames
        .iter()
        .map(|frame| serde_json::from_str(&frame.data).expect("frame data"))
        .collect()
}

fn set_limits(harness: &Harness, id: &str, change: impl FnOnce(&mut StreamLimits)) {
    let session = harness.server.lookup(id).expect("session");
    let mut limits = session.events.stream_limits();
    change(&mut limits);
    session.events.set_stream_limits(limits);
}

/// The offset at the end of segment `segment`, from the size of its file.
fn end_of_segment(harness: &Harness, id: &str, segment: u64) -> String {
    let prefix = format!("{segment:016}.");
    let entry = std::fs::read_dir(events_directory(harness, id))
        .expect("event log directory")
        .map(|entry| entry.expect("entry"))
        .find(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .expect("segment file");
    format!(
        "{segment:016}_{:016}",
        entry.metadata().expect("metadata").len()
    )
}

fn has_header(reply: &Reply, name: &str) -> bool {
    reply.headers.contains_key(name)
}

fn error_code(reply: &Reply) -> String {
    reply.json()["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Runs the future until it ends; fails the test after ten seconds.
async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("finished in time")
}

/// Waits until a stream reader subscribed to the session's appends.
async fn reader_subscribed(harness: &Harness, id: &str) {
    let session = harness.server.lookup(id).expect("session");
    while session.events.subscribed_readers() == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

fn assert_guarded(reply: &Reply) {
    assert_eq!(reply.header("cache-control"), "no-store");
    assert_eq!(reply.header("x-content-type-options"), "nosniff");
}

// ---- catch-up ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn catch_up_returns_the_messages_of_the_turn_from_the_oldest_offset() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (turn_id, frames) = run_streamed_turn(&harness, &id, "hi").await;
    let (_, from_events) = events_of(&harness, &id, &turn_id, "", &[]).await;
    assert_eq!(frames, from_events);
    let expected = frame_messages(&frames);
    let tail = end_of_segment(&harness, &id, 1);

    let by_offset = format!("?offset={FIRST}");
    for query in ["", "?offset=-1", by_offset.as_str()] {
        let reply = get(&harness, &id, query).await;
        assert_eq!(messages(&reply), expected, "{query}");
        assert_eq!(reply.header("content-type"), "application/json");
        assert_guarded(&reply);
        assert_eq!(reply.header("stream-next-offset"), tail, "{query}");
        assert_eq!(reply.header("stream-up-to-date"), "true", "{query}");
        assert!(!has_header(&reply, "stream-cursor"));
    }
    assert_eq!(expected.last().expect("records")["type"], "turn_end");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn catch_up_pages_through_two_segments_and_returns_every_message_once() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (_, first) = run_streamed_turn(&harness, &id, "one").await;
    let (_, second) = run_streamed_turn(&harness, &id, "two").await;
    let mut expected = frame_messages(&first);
    expected.extend(frame_messages(&second));
    set_limits(&harness, &id, |limits| limits.max_read_bytes = 1);

    let (mut collected, mut up_to_date, mut nexts) = (Vec::new(), Vec::new(), Vec::new());
    let mut query = String::new();
    loop {
        let reply = get(&harness, &id, &query).await;
        collected.extend(messages(&reply));
        let next = reply.header("stream-next-offset").to_string();
        up_to_date.push(has_header(&reply, "stream-up-to-date"));
        query = format!("?offset={next}");
        nexts.push(next);
        if *up_to_date.last().expect("a response") {
            break;
        }
        assert!(up_to_date.len() <= expected.len(), "paging does not end");
    }
    assert_eq!(collected, expected);
    // One record per response; only the last response reaches the tail.
    assert_eq!(up_to_date.len(), expected.len());
    assert!(up_to_date[..up_to_date.len() - 1].iter().all(|up| !up));
    // The reader moved from the first segment into the second.
    assert!(
        nexts
            .iter()
            .any(|next| next.starts_with("0000000000000001_"))
    );
    assert!(
        nexts
            .iter()
            .any(|next| next.starts_with("0000000000000002_"))
    );
    assert_eq!(nexts.last(), Some(&end_of_segment(&harness, &id, 2)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn catch_up_continues_in_the_next_segment_at_the_end_of_an_ended_one() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (_, first) = run_streamed_turn(&harness, &id, "one").await;
    let (_, second) = run_streamed_turn(&harness, &id, "two").await;
    let end_of_first = end_of_segment(&harness, &id, 1);
    let tail = end_of_segment(&harness, &id, 2);

    // A response lies in one segment: the first turn only, not yet at the
    // tail, and the next offset is the start of the second segment.
    let reply = get(&harness, &id, "").await;
    assert_eq!(messages(&reply), frame_messages(&first));
    assert_eq!(
        reply.header("stream-next-offset"),
        "0000000000000002_0000000000000000"
    );
    assert!(!has_header(&reply, "stream-up-to-date"));

    // A read that starts at the end of the first segment returns the second.
    let reply = get(&harness, &id, &format!("?offset={end_of_first}")).await;
    assert_eq!(messages(&reply), frame_messages(&second));
    assert_eq!(reply.header("stream-next-offset"), tail);
    assert_eq!(reply.header("stream-up-to-date"), "true");
    assert_eq!(
        reply.header("etag"),
        format!("\"{id}:{end_of_first}:{tail}\"")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offset_now_returns_no_messages_and_the_tail() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "hi").await;
    let reply = get(&harness, &id, "?offset=now").await;
    assert_eq!(messages(&reply), Vec::<Value>::new());
    assert_eq!(reply.body, "[]");
    assert_eq!(
        reply.header("stream-next-offset"),
        end_of_segment(&harness, &id, 1)
    );
    assert_eq!(reply.header("stream-up-to-date"), "true");
    assert!(!has_header(&reply, "etag"));
    assert_guarded(&reply);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_etag_names_the_session_and_both_offsets_and_a_match_answers_304() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "hi").await;
    let tail = end_of_segment(&harness, &id, 1);
    let etag = format!("\"{id}:{FIRST}:{tail}\"");

    let reply = get(&harness, &id, "").await;
    assert_eq!(reply.header("etag"), etag);

    let query = format!("?offset={FIRST}");
    let path = format!("{}{query}", path(&id));
    let same = harness
        .send_with("GET", &path, None, &[("if-none-match", etag.as_bytes())])
        .await;
    assert_eq!(same.status, StatusCode::NOT_MODIFIED);
    assert!(same.body.is_empty());
    assert_eq!(same.header("etag"), etag);
    assert_guarded(&same);

    let other = harness
        .send_with("GET", &path, None, &[("if-none-match", b"\"other\"")])
        .await;
    assert_eq!(other.status, StatusCode::OK);
    assert_eq!(messages(&other), messages(&reply));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_persistent_session_without_a_turn_is_an_empty_stream() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let by_offset = format!("?offset={FIRST}");
    for query in ["", "?offset=now", by_offset.as_str()] {
        let reply = get(&harness, &id, query).await;
        assert_eq!(reply.body, "[]", "{query}");
        assert_eq!(reply.header("stream-next-offset"), FIRST, "{query}");
        assert_eq!(reply.header("stream-up-to-date"), "true", "{query}");
    }
}

// ---- long-poll ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_poll_waits_for_the_first_durable_records() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let gate = Arc::new(AtomicBool::new(false));
    session.events.set_ownership(gated_ownership(&gate));
    // The turn runs, but no record is durable while the gate is shut.
    let response = post_turn(&harness, &id, "hi", false).await;

    let query = format!("?offset={FIRST}&live=long-poll");
    let poll = get(&harness, &id, &query);
    let open_gate = async {
        reader_subscribed(&harness, &id).await;
        gate.store(true, Ordering::SeqCst);
    };
    let (reply, ()) = within(async { tokio::join!(poll, open_gate) }).await;

    let records = messages(&reply);
    assert_eq!(records[0]["type"], "user_message");
    assert!(!reply.header("stream-cursor").is_empty());
    assert!(
        reply
            .header("etag")
            .starts_with(&format!("\"{id}:{FIRST}:"))
    );
    assert_guarded(&reply);
    assert_eq!(ends_of(SseReader::new(response)).await.2, turn::TURN_OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_poll_answers_at_once_when_records_exist() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (_, frames) = run_streamed_turn(&harness, &id, "hi").await;
    let reply = within(get(&harness, &id, "?offset=-1&live=long-poll&cursor=5")).await;
    assert_eq!(messages(&reply), frame_messages(&frames));
    // The request cursor is far below the current interval number.
    let cursor: u64 = reply.header("stream-cursor").parse().expect("integer");
    assert!(cursor > 5, "{cursor}");
    assert_eq!(reply.header("stream-up-to-date"), "true");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_poll_without_data_answers_204_after_the_timeout() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    set_limits(&harness, &id, |limits| {
        limits.long_poll_timeout = Duration::from_millis(150);
    });
    let started = std::time::Instant::now();
    let reply = within(get(
        &harness,
        &id,
        &format!("?offset={FIRST}&live=long-poll&cursor=99999999999"),
    ))
    .await;
    assert!(started.elapsed() >= Duration::from_millis(150));
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
    assert!(reply.body.is_empty());
    assert_eq!(reply.header("stream-next-offset"), FIRST);
    assert_eq!(reply.header("stream-up-to-date"), "true");
    assert_eq!(reply.header("stream-cursor"), "100000000000");
    assert_guarded(&reply);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_poll_at_now_waits_even_when_older_records_exist() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "hi").await;
    set_limits(&harness, &id, |limits| {
        limits.long_poll_timeout = Duration::from_millis(200);
    });
    let started = std::time::Instant::now();
    let reply = within(get(&harness, &id, "?offset=now&live=long-poll")).await;
    assert!(started.elapsed() >= Duration::from_millis(200));
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert_eq!(
        reply.header("stream-next-offset"),
        end_of_segment(&harness, &id, 1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_poll_at_now_returns_the_records_of_the_next_turn() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "one").await;
    let end_of_first = end_of_segment(&harness, &id, 1);

    let poll = get(&harness, &id, "?offset=now&live=long-poll");
    let start_turn = async {
        reader_subscribed(&harness, &id).await;
        post_turn(&harness, &id, "two", false).await
    };
    let (reply, response) = within(async { tokio::join!(poll, start_turn) }).await;
    let records = messages(&reply);
    assert_eq!(records[0]["type"], "user_message");
    assert!(!has_header(&reply, "etag"), "no validator for now");
    assert!(
        reply.header("stream-next-offset") > end_of_first.as_str(),
        "{}",
        reply.header("stream-next-offset")
    );
    ends_of(SseReader::new(response)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_poll_on_a_session_without_a_turn_receives_the_first_turn() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let query = format!("?offset={FIRST}&live=long-poll");
    let poll = get(&harness, &id, &query);
    let start_turn = async {
        reader_subscribed(&harness, &id).await;
        post_turn(&harness, &id, "hi", false).await
    };
    let (reply, response) = within(async { tokio::join!(poll, start_turn) }).await;
    assert_eq!(messages(&reply)[0]["type"], "user_message");
    ends_of(SseReader::new(response)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_shutdown_of_the_server_ends_a_long_poll() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    // The timeout is the default 30 s; only the shutdown can end the wait in
    // time.
    let query = format!("?offset={FIRST}&live=long-poll");
    let poll = get(&harness, &id, &query);
    let shut_down = async {
        reader_subscribed(&harness, &id).await;
        harness.server.cancel_token().cancel();
    };
    let (reply, ()) = within(async { tokio::join!(poll, shut_down) }).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert_eq!(reply.header("stream-next-offset"), FIRST);
}

// ---- SSE ----

fn control_of(frame: &Frame) -> Value {
    assert_eq!(frame.event, "control");
    serde_json::from_str(&frame.data).expect("control data")
}

fn data_of(frame: &Frame) -> Vec<Value> {
    assert_eq!(frame.event, "data");
    serde_json::from_str::<Value>(&frame.data)
        .expect("a JSON array")
        .as_array()
        .expect("an array")
        .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sse_sends_the_existing_records_and_a_control_event_at_the_tail() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (_, frames) = run_streamed_turn(&harness, &id, "hi").await;
    set_limits(&harness, &id, |limits| {
        limits.sse_lifetime = Duration::from_millis(400);
    });
    let response = harness
        .raw(
            "GET",
            &format!("{}?offset=-1&live=sse", path(&id)),
            None,
            &[],
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");

    // The connection closes when its lifetime ends.
    let received = within(SseReader::new(response).all()).await;
    let kinds: Vec<&str> = received.iter().map(|frame| frame.event.as_str()).collect();
    assert_eq!(kinds, ["data", "control"]);
    assert_eq!(data_of(&received[0]), frame_messages(&frames));
    let control = control_of(&received[1]);
    assert_eq!(control["upToDate"], true);
    assert_eq!(
        control["streamNextOffset"],
        end_of_segment(&harness, &id, 1)
    );
    assert!(
        control["streamCursor"]
            .as_str()
            .is_some_and(|text| text.parse::<u64>().is_ok())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sse_at_the_tail_sends_one_control_event_at_once_and_then_waits() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "hi").await;
    set_limits(&harness, &id, |limits| {
        limits.sse_lifetime = Duration::from_millis(600);
    });
    let response = harness
        .raw(
            "GET",
            &format!("{}?offset=now&live=sse", path(&id)),
            None,
            &[],
        )
        .await;
    let mut reader = SseReader::new(response);
    let first = within(reader.next()).await.expect("a control event");
    let control = control_of(&first);
    assert_eq!(control["upToDate"], true);
    assert_eq!(
        control["streamNextOffset"],
        end_of_segment(&harness, &id, 1)
    );
    assert!(
        harness
            .metrics_body()
            .await
            .contains("otto_event_stream_clients 1")
    );
    // Nothing else is sent until the lifetime ends the connection.
    assert!(within(reader.next()).await.is_none());
    assert!(
        harness
            .metrics_body()
            .await
            .contains("otto_event_stream_clients 0")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sse_sends_records_that_become_durable_later() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    set_limits(&harness, &id, |limits| {
        limits.sse_lifetime = Duration::from_secs(30);
    });
    let response = harness
        .raw(
            "GET",
            &format!("{}?offset=now&live=sse", path(&id)),
            None,
            &[],
        )
        .await;
    let mut reader = SseReader::new(response);
    let initial = control_of(&within(reader.next()).await.expect("a control event"));
    assert_eq!(initial["streamNextOffset"], FIRST);

    let turn_response = post_turn(&harness, &id, "hi", false).await;
    let turn_id = turn_header(&turn_response);
    let (mut received, mut kinds) = (Vec::new(), Vec::new());
    let last_control = loop {
        let frame = within(reader.next()).await.expect("the connection is open");
        kinds.push(frame.event.clone());
        if frame.event == "data" {
            received.extend(data_of(&frame));
        } else if received
            .last()
            .is_some_and(|last| last["type"] == "turn_end")
        {
            break control_of(&frame);
        }
    };
    // Every `data` event is followed by its `control` event.
    for pair in kinds.chunks(2) {
        assert_eq!(pair, ["data", "control"]);
    }
    assert_eq!(last_control["upToDate"], true);
    assert_eq!(
        last_control["streamNextOffset"],
        end_of_segment(&harness, &id, 1)
    );
    let (_, frames) = events_of(&harness, &id, &turn_id, "", &[]).await;
    assert_eq!(received, frame_messages(&frames));
}

// ---- HEAD ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn head_returns_the_tail_without_a_body() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let empty = harness.send("HEAD", &path(&id), None).await;
    assert_eq!(empty.status, StatusCode::OK);
    assert_eq!(empty.header("stream-next-offset"), FIRST);

    run_streamed_turn(&harness, &id, "hi").await;
    let reply = harness.send("HEAD", &path(&id), None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.is_empty());
    assert_eq!(reply.header("content-type"), "application/json");
    assert_eq!(
        reply.header("stream-next-offset"),
        end_of_segment(&harness, &id, 1)
    );
    assert_guarded(&reply);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn head_refuses_an_unknown_and_a_non_persistent_session() {
    let harness = Harness::with(options(false));
    let id = harness.create().await;
    assert_eq!(
        harness.send("HEAD", &path(&id), None).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        harness.send("HEAD", &path("nope"), None).await.status,
        StatusCode::NOT_FOUND
    );
}

// ---- errors ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offset_that_is_not_a_position_of_the_log_is_invalid() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "hi").await;
    let tail = end_of_segment(&harness, &id, 1);
    let position: u64 = tail[17..].parse().expect("position");
    let beyond = format!("0000000000000001_{:016}", position + 1000);
    for offset in [
        "abc",
        "",
        "1_2",
        // Inside the first record.
        "0000000000000001_0000000000000001",
        beyond.as_str(),
        // A segment above the newest.
        "0000000000000009_0000000000000000",
    ] {
        let reply = get(&harness, &id, &format!("?offset={offset}")).await;
        assert_eq!(
            reply.status,
            StatusCode::BAD_REQUEST,
            "{offset}: {}",
            reply.body
        );
        assert_eq!(error_code(&reply), "invalid_offset", "{offset}");
        assert_guarded(&reply);
    }
    // The same on a log with no segment: only the initial offset is valid.
    let empty = harness.create().await;
    let reply = get(
        &harness,
        &empty,
        "?offset=0000000000000001_0000000000000005",
    )
    .await;
    assert_eq!(error_code(&reply), "invalid_offset");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bad_live_parameter_is_a_bad_request() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    for query in [
        "?offset=now&live=x",
        "?live=long-poll",
        "?live=sse",
        "?offset=now&live=",
    ] {
        let reply = get(&harness, &id, query).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(error_code(&reply), "bad_request", "{query}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_and_a_non_persistent_session_are_not_found() {
    let harness = Harness::with(options(false));
    let id = harness.create().await;
    let memory = get(&harness, &id, "").await;
    assert_eq!(memory.status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&memory), "not_found");
    assert!(memory.body.contains("no event log"), "{}", memory.body);
    let unknown = get(&harness, "nope", "").await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&unknown), "not_found");
    assert_guarded(&unknown);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offset_in_a_deleted_segment_is_gone() {
    let harness = Harness::with(HarnessOptions {
        event_retention: Some(Duration::from_millis(1)),
        ..options(true)
    });
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "one").await;
    let (_, second) = run_streamed_turn(&harness, &id, "two").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Retention runs when a segment begins and never deletes the newest
    // segment: the third turn deletes the first turn's segment and keeps the
    // second's, which was the newest then.
    let (_, third) = run_streamed_turn(&harness, &id, "three").await;

    let gone = get(&harness, &id, &format!("?offset={FIRST}")).await;
    assert_eq!(gone.status, StatusCode::GONE, "{}", gone.body);
    assert_eq!(error_code(&gone), "offset_expired");
    assert_guarded(&gone);
    // The default start is the oldest retained offset.
    let oldest = get(&harness, &id, "").await;
    assert_eq!(messages(&oldest), frame_messages(&second));
    let next = oldest.headers["stream-next-offset"]
        .to_str()
        .expect("offset header")
        .to_string();
    let rest = get(&harness, &id, &format!("?offset={next}")).await;
    assert_eq!(messages(&rest), frame_messages(&third));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_methods_on_the_path_answer_405() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    for method in ["POST", "PUT", "DELETE"] {
        let reply = harness.send(method, &path(&id), Some("{}")).await;
        assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
}

// ---- eviction ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reader_sees_every_event_once_across_the_eviction_of_its_session() {
    let harness = Harness::with(HarnessOptions {
        session_idle_timeout: Some(Duration::ZERO),
        ..options(true)
    });
    let id = harness.create().await;
    let (first_turn, first) = run_streamed_turn(&harness, &id, "one").await;
    harness.wait_turn_done(&id, &first_turn).await;
    let reply = get(&harness, &id, "").await;
    assert_eq!(messages(&reply), frame_messages(&first));
    let read_to = reply.header("stream-next-offset").to_string();

    assert_eq!(harness.server.sweep_idle_sessions().await, vec![id.clone()]);
    assert!(harness.server.lookup(&id).is_none());
    // The turn re-opens the session.
    let (_, second) = run_streamed_turn(&harness, &id, "two").await;

    let reply = get(&harness, &id, &format!("?offset={read_to}")).await;
    assert_eq!(messages(&reply), frame_messages(&second));
    assert_eq!(reply.header("stream-up-to-date"), "true");
}

// ---- authorization ----

#[tokio::test]
async fn both_operations_are_registered_and_authorized_on_their_own() {
    assert_eq!(OperationId::SessionStreamRead.method(), Method::GET);
    assert_eq!(OperationId::SessionStreamHead.method(), Method::HEAD);
    assert_eq!(
        OperationId::SessionStreamRead.path(),
        OperationId::SessionStreamHead.path()
    );
    assert!(OperationId::ALL.contains(&OperationId::SessionStreamRead));
    assert!(OperationId::ALL.contains(&OperationId::SessionStreamHead));

    let harness = Harness::with(options(true));
    let id = harness.create().await;
    for (method, operation) in [("GET", "SessionStreamRead"), ("HEAD", "SessionStreamHead")] {
        let request = Request::builder()
            .method(method)
            .uri(path(&id))
            .body(Body::empty())
            .expect("request");
        let response = harness
            .server
            .router_for(Principal::Client {
                name: "test-client".to_string(),
            })
            .oneshot(request)
            .await
            .expect("infallible");
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{method}");
        assert!(
            harness
                .logged()
                .contains(&format!("operation={operation} principal=test-client")),
            "{method}: {}",
            harness.logged()
        );
    }
}

#[tokio::test]
async fn the_token_gate_covers_the_stream_routes() {
    let harness = Harness::with(HarnessOptions {
        token: "secret".to_string(),
        ..options(true)
    });
    for method in ["GET", "HEAD"] {
        let reply = harness.send(method, &path("anything"), None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method}");
    }
}
