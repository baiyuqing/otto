//! The turn stream routes: `GET` and `HEAD /v1/streams/sessions/{id}/turns/{turn_id}`.

use super::event_log_cases::{STOPPED_TURN, events_of, options, run_streamed_turn, session_file};
use super::stream_fixtures::*;
use super::*;
use crate::authorization::{OperationId, Principal};
use otto_session::event_log::EventLog;

fn turn_path(id: &str, turn_id: &str) -> String {
    format!("{}/turns/{turn_id}", path(id))
}

async fn get_turn(harness: &Harness, id: &str, turn_id: &str, query: &str) -> Reply {
    harness
        .send("GET", &format!("{}{query}", turn_path(id, turn_id)), None)
        .await
}

fn closed(reply: &Reply) -> bool {
    reply.header("stream-closed") == "true"
}

/// A persistent session whose turn is held by the provider after its first
/// delta, once that delta is durable.
struct Running {
    harness: Harness,
    id: String,
    turn_id: String,
    gate: CancellationToken,
    reader: SseReader,
}

impl Running {
    async fn start() -> Self {
        let (gate, mut gated_options) = gated();
        gated_options.persistent = true;
        let harness = Harness::with(gated_options);
        let id = harness.create().await;
        let response = post_turn(&harness, &id, "hi", false).await;
        let turn_id = turn_header(&response);
        let mut reader = SseReader::new(response);
        loop {
            let frame = within(reader.next()).await.expect("a frame");
            if frame.event == "text_delta" {
                break;
            }
        }
        Self {
            harness,
            id,
            turn_id,
            gate,
            reader,
        }
    }

    async fn get(&self, query: &str) -> Reply {
        get_turn(&self.harness, &self.id, &self.turn_id, query).await
    }

    /// Lets the turn finish and waits until its stream ends.
    async fn finish(self) -> (Harness, String, String) {
        self.gate.cancel();
        within(self.reader.all()).await;
        (self.harness, self.id, self.turn_id)
    }
}

/// Leaves an unended segment of `turn_id` with two durable records, as a turn
/// whose log stopped being written does.
fn abandoned_segment(harness: &Harness, id: &str, turn_id: &str) {
    let session = harness.server.lookup(id).expect("session");
    let log = session.events.open().expect("open").expect("a log");
    let mut writer = log.begin_segment(turn_id).expect("begin segment");
    writer
        .append(&[
            br#"{"type":"user_message","text":"lost"}"#.to_vec(),
            br#"{"type":"text_delta","text":"par"}"#.to_vec(),
        ])
        .expect("append");
}

// ---- catch-up and closure ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finished_turn_is_read_to_its_end_and_closed() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (turn_id, frames) = run_streamed_turn(&harness, &id, "hi").await;
    let (_, from_events) = events_of(&harness, &id, &turn_id, "", &[]).await;
    assert_eq!(frames, from_events);

    let reply = get_turn(&harness, &id, &turn_id, "?offset=-1").await;
    assert_eq!(messages(&reply), frame_messages(&from_events));
    let end = end_of_segment(&harness, &id, 1);
    assert_eq!(reply.header("stream-next-offset"), end);
    assert_eq!(reply.header("stream-up-to-date"), "true");
    assert!(closed(&reply));
    assert!(!has_header(&reply, "stream-cursor"));
    assert_guarded(&reply);

    let again = get_turn(&harness, &id, &turn_id, &format!("?offset={end}")).await;
    assert_eq!(again.body, "[]");
    assert_eq!(again.header("stream-next-offset"), end);
    assert_eq!(again.header("stream-up-to-date"), "true");
    assert!(closed(&again));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_stream_never_leaves_its_segment() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (first_id, first) = run_streamed_turn(&harness, &id, "one").await;
    let (second_id, second) = run_streamed_turn(&harness, &id, "two").await;

    let reply = get_turn(&harness, &id, &first_id, "").await;
    assert_eq!(messages(&reply), frame_messages(&first));
    // The session stream continues in segment 2 at this offset; the turn
    // stream stays in segment 1.
    assert_eq!(
        reply.header("stream-next-offset"),
        end_of_segment(&harness, &id, 1)
    );
    assert!(closed(&reply));
    let past = get_turn(&harness, &id, &first_id, "?offset=now").await;
    assert_eq!(
        past.header("stream-next-offset"),
        end_of_segment(&harness, &id, 1)
    );

    let reply = get_turn(&harness, &id, &second_id, "").await;
    assert_eq!(messages(&reply), frame_messages(&second));
    assert_eq!(
        reply.header("stream-next-offset"),
        end_of_segment(&harness, &id, 2)
    );
    assert!(closed(&reply));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paging_closes_only_on_the_last_response() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (turn_id, frames) = run_streamed_turn(&harness, &id, "hi").await;
    set_limits(&harness, &id, |limits| limits.max_read_bytes = 1);

    let (mut collected, mut closes) = (Vec::new(), Vec::new());
    let mut query = String::new();
    loop {
        let reply = get_turn(&harness, &id, &turn_id, &query).await;
        collected.extend(messages(&reply));
        closes.push(closed(&reply));
        query = format!("?offset={}", reply.header("stream-next-offset"));
        if closes.last() == Some(&true) {
            break;
        }
        assert!(closes.len() <= frames.len(), "paging does not end");
    }
    assert_eq!(collected, frame_messages(&frames));
    assert_eq!(closes.len(), frames.len());
    assert!(closes[..closes.len() - 1].iter().all(|closed| !closed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_running_turn_is_open_and_a_long_poll_follows_it_to_its_end() {
    let running = Running::start().await;
    let reply = running.get("").await;
    assert!(!messages(&reply).is_empty());
    assert!(!closed(&reply));
    assert_eq!(reply.header("stream-up-to-date"), "true");
    let next = reply.header("stream-next-offset").to_string();
    assert!(next.starts_with("0000000000000001_"), "{next}");

    let query = format!("?offset={next}&live=long-poll");
    let poll = get_turn(&running.harness, &running.id, &running.turn_id, &query);
    let release = async {
        reader_subscribed(&running.harness, &running.id).await;
        running.gate.cancel();
    };
    let (polled, ()) = within(async { tokio::join!(poll, release) }).await;
    assert!(!messages(&polled).is_empty());

    let (harness, id, turn_id) = running.finish().await;
    let end = end_of_segment(&harness, &id, 1);
    // At the end of the ended segment a long-poll answers at once, although
    // the long-poll timeout is 30 s.
    let started = std::time::Instant::now();
    let query = format!("?offset={end}&live=long-poll");
    let reply = within(get_turn(&harness, &id, &turn_id, &query)).await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert_eq!(reply.header("stream-next-offset"), end);
    assert_eq!(reply.header("stream-up-to-date"), "true");
    assert!(closed(&reply));
    assert!(!has_header(&reply, "stream-cursor"));
}

// ---- SSE ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sse_follows_a_running_turn_and_ends_with_a_closing_control_event() {
    let running = Running::start().await;
    set_limits(&running.harness, &running.id, |limits| {
        limits.sse_lifetime = Duration::from_secs(60);
    });
    let response = running
        .harness
        .raw(
            "GET",
            &format!(
                "{}?offset=-1&live=sse",
                turn_path(&running.id, &running.turn_id)
            ),
            None,
            &[],
        )
        .await;
    let mut stream = SseReader::new(response);
    let first_data = within(stream.next()).await.expect("data");
    let first_control = within(stream.next()).await.expect("control");
    let mut received = data_of(&first_data);
    assert_eq!(control_of(&first_control)["upToDate"], true);
    assert!(control_of(&first_control).get("streamClosed").is_none());

    running.gate.cancel();
    let mut last = Value::Null;
    while let Some(frame) = within(stream.next()).await {
        if frame.event == "data" {
            received.extend(data_of(&frame));
        } else {
            last = control_of(&frame);
        }
    }
    // The connection ended by itself, long before its 60 s lifetime, and its
    // last event closes the stream.
    assert_eq!(last["streamClosed"], true);
    assert!(last.get("streamCursor").is_none(), "{last}");

    let (harness, id, turn_id) = running.finish().await;
    let (_, frames) = events_of(&harness, &id, &turn_id, "", &[]).await;
    assert_eq!(received, frame_messages(&frames));
    assert_eq!(last["streamNextOffset"], end_of_segment(&harness, &id, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sse_at_the_end_of_a_finished_turn_sends_one_closing_control_event() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (turn_id, _) = run_streamed_turn(&harness, &id, "hi").await;
    let end = end_of_segment(&harness, &id, 1);
    for offset in [end.as_str(), "now"] {
        let response = harness
            .raw(
                "GET",
                &format!("{}?offset={offset}&live=sse", turn_path(&id, &turn_id)),
                None,
                &[],
            )
            .await;
        let frames = within(SseReader::new(response).all()).await;
        assert_eq!(frames.len(), 1, "{offset}: {frames:?}");
        let control = control_of(&frames[0]);
        assert_eq!(control["streamClosed"], true);
        assert_eq!(control["streamNextOffset"], end);
    }
}

// ---- now ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offset_now_on_a_finished_turn_answers_the_closure_in_every_mode() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (turn_id, _) = run_streamed_turn(&harness, &id, "hi").await;
    let end = end_of_segment(&harness, &id, 1);

    let catch_up = get_turn(&harness, &id, &turn_id, "?offset=now").await;
    assert_eq!(catch_up.body, "[]");
    assert!(closed(&catch_up));
    assert_eq!(catch_up.header("stream-up-to-date"), "true");
    assert_eq!(catch_up.header("stream-next-offset"), end);
    assert!(!has_header(&catch_up, "etag"));

    let poll = within(get_turn(
        &harness,
        &id,
        &turn_id,
        "?offset=now&live=long-poll",
    ))
    .await;
    assert_eq!(poll.status, StatusCode::NO_CONTENT);
    assert!(closed(&poll));
    assert_eq!(poll.header("stream-next-offset"), end);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_poll_at_now_on_a_running_turn_waits_and_is_not_closed() {
    let running = Running::start().await;
    set_limits(&running.harness, &running.id, |limits| {
        limits.long_poll_timeout = Duration::from_millis(200);
    });
    let started = std::time::Instant::now();
    let reply = within(running.get("?offset=now&live=long-poll")).await;
    assert!(started.elapsed() >= Duration::from_millis(200));
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(!closed(&reply));
    assert!(!reply.header("stream-cursor").is_empty());
    running.finish().await;
}

// ---- HEAD ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn head_reports_the_end_of_the_segment_and_its_closure() {
    let running = Running::start().await;
    let open = running
        .harness
        .send("HEAD", &turn_path(&running.id, &running.turn_id), None)
        .await;
    assert_eq!(open.status, StatusCode::OK);
    assert!(open.body.is_empty());
    assert!(!closed(&open));
    assert_eq!(open.header("content-type"), "application/json");
    assert!(
        open.header("stream-next-offset")
            .starts_with("0000000000000001_")
    );
    assert_guarded(&open);

    let (harness, id, turn_id) = running.finish().await;
    let done = harness.send("HEAD", &turn_path(&id, &turn_id), None).await;
    assert_eq!(done.status, StatusCode::OK);
    assert!(closed(&done));
    assert_eq!(
        done.header("stream-next-offset"),
        end_of_segment(&harness, &id, 1)
    );
}

// ---- closure, validators and a segment that is never ended by its own writer ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_segment_closes_when_the_next_turn_appends_and_its_etag_changes() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "one").await;
    abandoned_segment(&harness, &id, STOPPED_TURN);
    let end = end_of_segment(&harness, &id, 2);

    // The segment has no `turn_end` and no later segment: the stream is open.
    let open = get_turn(&harness, &id, STOPPED_TURN, "").await;
    assert_eq!(messages(&open).len(), 2);
    assert!(!closed(&open));
    assert_eq!(open.header("stream-next-offset"), end);
    let before = get_turn(&harness, &id, STOPPED_TURN, &format!("?offset={end}")).await;
    let open_tag = format!("\"{id}:{end}:{end}\"");
    assert_eq!(before.header("etag"), open_tag);
    assert!(!closed(&before));

    // A long-poll at the end waits; the first append of the next turn wakes it
    // and the segment is then ended by the later segment.
    let query = format!("?offset={end}&live=long-poll");
    let poll = get_turn(&harness, &id, STOPPED_TURN, &query);
    let next_turn = async {
        reader_subscribed(&harness, &id).await;
        post_turn(&harness, &id, "two", false).await
    };
    let (reply, response) = within(async { tokio::join!(poll, next_turn) }).await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert!(closed(&reply));
    assert_eq!(reply.header("stream-next-offset"), end);
    ends_of(SseReader::new(response)).await;

    // The same range now carries the closure, in its validator too.
    let after = get_turn(&harness, &id, STOPPED_TURN, &format!("?offset={end}")).await;
    assert_eq!(after.body, "[]");
    assert!(closed(&after));
    let closed_tag = format!("\"{id}:{end}:{end}:c\"");
    assert_eq!(after.header("etag"), closed_tag);
    let path = format!("{}?offset={end}", turn_path(&id, STOPPED_TURN));
    let stale = harness
        .send_with(
            "GET",
            &path,
            None,
            &[("if-none-match", open_tag.as_bytes())],
        )
        .await;
    assert_eq!(stale.status, StatusCode::OK);
    assert!(closed(&stale));
    let fresh = harness
        .send_with(
            "GET",
            &path,
            None,
            &[("if-none-match", closed_tag.as_bytes())],
        )
        .await;
    assert_eq!(fresh.status, StatusCode::NOT_MODIFIED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_stopped_by_a_restart_ends_interrupted_and_is_closed() {
    let mut harness = Harness::with(options(true));
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "hi").await;
    {
        let log = EventLog::open(&session_file(&harness, &id), None, None).expect("open log");
        let mut writer = log.begin_segment(STOPPED_TURN).expect("begin segment");
        writer
            .append(&[
                br#"{"type":"user_message","text":"lost"}"#.to_vec(),
                br#"{"type":"text_delta","text":"par"}"#.to_vec(),
            ])
            .expect("append");
    }
    harness.restart().await;
    harness
        .server
        .resume_or_create(&id, None)
        .await
        .expect("the session opens again");

    let reply = get_turn(&harness, &id, STOPPED_TURN, "").await;
    let records = messages(&reply);
    let last = records.last().expect("records");
    assert_eq!(last["type"], "turn_end");
    assert_eq!(last["status"], "interrupted");
    assert!(closed(&reply));
}

// ---- which turns have a stream ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_without_a_segment_is_not_found() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    run_streamed_turn(&harness, &id, "hi").await;
    for turn_id in ["not-a-turn", "..", STOPPED_TURN] {
        let reply = get_turn(&harness, &id, turn_id, "").await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{turn_id}");
        assert_eq!(error_code(&reply), "not_found");
        assert!(reply.body.contains("turn not found"), "{}", reply.body);
        assert_guarded(&reply);
        let head = harness.send("HEAD", &turn_path(&id, turn_id), None).await;
        assert_eq!(head.status, StatusCode::NOT_FOUND, "{turn_id}");
    }
    let unknown_session = get_turn(&harness, "nope", STOPPED_TURN, "").await;
    assert_eq!(unknown_session.status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_non_persistent_session_has_no_turn_stream() {
    let harness = Harness::with(options(false));
    let id = harness.create().await;
    let (turn_id, _) = run_streamed_turn(&harness, &id, "hi").await;
    let reply = get_turn(&harness, &id, &turn_id, "").await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert!(reply.body.contains("no event log"), "{}", reply.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_canceled_while_queued_has_no_stream() {
    let (gate, mut gated_options) = gated();
    gated_options.persistent = true;
    let harness = Harness::with(gated_options);
    let id = harness.create().await;
    let first = post_turn(&harness, &id, "one", false).await;
    harness.provider.wait_started(1).await;
    let second = post_turn(&harness, &id, "two", true).await;
    let second_id = turn_header(&second);
    let cancel = harness
        .send(
            "POST",
            &format!("/v1/sessions/{id}/turns/{second_id}/cancel"),
            None,
        )
        .await;
    assert_eq!(cancel.status, StatusCode::ACCEPTED);

    let reply = within(get_turn(&harness, &id, &second_id, "")).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    gate.cancel();
    ends_of(SseReader::new(first)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_segment_deleted_by_retention_is_not_found() {
    let harness = Harness::with(HarnessOptions {
        event_retention: Some(Duration::from_millis(1)),
        ..options(true)
    });
    let id = harness.create().await;
    let (first_id, _) = run_streamed_turn(&harness, &id, "one").await;
    let (second_id, second) = run_streamed_turn(&harness, &id, "two").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Retention runs when a segment begins and never deletes the newest
    // segment: the third turn deletes the first turn's segment only.
    run_streamed_turn(&harness, &id, "three").await;

    let gone = get_turn(&harness, &id, &first_id, "").await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND, "{}", gone.body);
    let kept = get_turn(&harness, &id, &second_id, "").await;
    assert_eq!(messages(&kept), frame_messages(&second));
}

// ---- waiting for the segment of a queued turn ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_for_a_queued_turn_waits_until_its_segment_exists() {
    let (gate, mut gated_options) = gated();
    gated_options.persistent = true;
    let harness = Harness::with(gated_options);
    let id = harness.create().await;
    let first = post_turn(&harness, &id, "one", false).await;
    harness.provider.wait_started(1).await;
    let second = post_turn(&harness, &id, "two", true).await;
    let second_id = turn_header(&second);

    let request = get_turn(&harness, &id, &second_id, "");
    let release = async {
        reader_subscribed(&harness, &id).await;
        gate.cancel();
    };
    let (reply, ()) = within(async { tokio::join!(request, release) }).await;
    // The reply may hold no record yet: the segment exists once it began.
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    ends_of(SseReader::new(first)).await;
    ends_of(SseReader::new(second)).await;
    let all = get_turn(&harness, &id, &second_id, "").await;
    assert_eq!(messages(&all)[0]["type"], "user_message");
    assert!(closed(&all));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_request_for_a_turn_that_stays_queued_is_not_found_after_the_wait() {
    let (gate, mut gated_options) = gated();
    gated_options.persistent = true;
    let harness = Harness::with(gated_options);
    let id = harness.create().await;
    let first = post_turn(&harness, &id, "one", false).await;
    harness.provider.wait_started(1).await;
    let second = post_turn(&harness, &id, "two", true).await;
    let second_id = turn_header(&second);
    set_limits(&harness, &id, |limits| {
        limits.segment_wait = Duration::from_millis(150);
    });

    let started = std::time::Instant::now();
    let reply = within(get_turn(&harness, &id, &second_id, "")).await;
    assert!(started.elapsed() >= Duration::from_millis(150));
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    let head = within(harness.send("HEAD", &turn_path(&id, &second_id), None)).await;
    assert_eq!(head.status, StatusCode::NOT_FOUND);
    gate.cancel();
    ends_of(SseReader::new(first)).await;
    ends_of(SseReader::new(second)).await;
}

// ---- errors ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offset_outside_the_segment_is_invalid() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (first_id, _) = run_streamed_turn(&harness, &id, "one").await;
    run_streamed_turn(&harness, &id, "two").await;
    let end = end_of_segment(&harness, &id, 1);
    let position: u64 = end[17..].parse().expect("position");
    let beyond = format!("0000000000000001_{:016}", position + 1000);
    for offset in [
        // A position of another segment.
        "0000000000000002_0000000000000000",
        // Inside the first record.
        "0000000000000001_0000000000000001",
        beyond.as_str(),
        "abc",
    ] {
        let reply = get_turn(&harness, &id, &first_id, &format!("?offset={offset}")).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{offset}");
        assert_eq!(error_code(&reply), "invalid_offset", "{offset}");
    }
    let reply = get_turn(&harness, &id, &first_id, "?offset=now&live=x").await;
    assert_eq!(error_code(&reply), "bad_request");
    let reply = get_turn(&harness, &id, &first_id, "?live=sse").await;
    assert_eq!(error_code(&reply), "bad_request");
    let reply = harness
        .send("POST", &turn_path(&id, &first_id), Some("{}"))
        .await;
    assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_turn_stream_operations_are_authorized_on_their_own() {
    assert_eq!(OperationId::SessionTurnStreamRead.method(), Method::GET);
    assert_eq!(OperationId::SessionTurnStreamHead.method(), Method::HEAD);
    assert_eq!(
        OperationId::SessionTurnStreamRead.path(),
        "/v1/streams/sessions/{id}/turns/{turn_id}"
    );
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    for (method, operation) in [
        ("GET", "SessionTurnStreamRead"),
        ("HEAD", "SessionTurnStreamHead"),
    ] {
        let request = Request::builder()
            .method(method)
            .uri(turn_path(&id, STOPPED_TURN))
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
