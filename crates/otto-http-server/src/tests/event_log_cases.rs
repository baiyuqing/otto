//! Turn events served from the session's event log.

use super::*;
use otto_session::event_log::EventLog;
use std::sync::atomic::AtomicBool;

const THREE_DELTAS: [&str; 3] = ["alpha", "beta", "gamma"];
/// A turn id no turn of these tests has: 32 lowercase hexadecimal characters.
pub(super) const STOPPED_TURN: &str = "abababababababababababababababab";

pub(super) fn options(persistent: bool) -> HarnessOptions {
    HarnessOptions {
        script: Script {
            deltas: THREE_DELTAS.iter().map(|text| text.to_string()).collect(),
            ..Script::default()
        },
        persistent,
        ..HarnessOptions::default()
    }
}

pub(super) fn session_file(harness: &Harness, id: &str) -> PathBuf {
    otto_session::session_directory(
        std::path::Path::new(&harness.factory.builder.session_root),
        &harness.factory.builder.workspace_path,
    )
    .expect("session directory")
    .join(format!("{id}.jsonl"))
}

pub(super) fn events_directory(harness: &Harness, id: &str) -> PathBuf {
    session_file(harness, id).with_file_name(format!("{id}.events"))
}

/// Posts a streamed turn and reads it to its end.
pub(super) async fn run_streamed_turn(
    harness: &Harness,
    session: &str,
    text: &str,
) -> (String, Vec<Frame>) {
    let response = post_turn(harness, session, text, false).await;
    assert_eq!(response.status(), StatusCode::OK);
    let turn_id = turn_header(&response);
    let frames = tokio::time::timeout(Duration::from_secs(10), SseReader::new(response).all())
        .await
        .expect("the stream ended");
    (turn_id, frames)
}

/// `GET .../events` and its frames when it answers 200.
pub(super) async fn events_of(
    harness: &Harness,
    session: &str,
    turn: &str,
    query: &str,
    headers: &[(&str, &[u8])],
) -> (StatusCode, Vec<Frame>) {
    let path = format!("/v1/sessions/{session}/turns/{turn}/events{query}");
    let response = harness.raw("GET", &path, None, headers).await;
    let status = response.status();
    if status != StatusCode::OK {
        return (status, Vec::new());
    }
    let frames = tokio::time::timeout(Duration::from_secs(10), SseReader::new(response).all())
        .await
        .expect("the stream ended");
    (status, frames)
}

/// The frames without the random turn id, so two runs compare equal.
fn shape(frames: &[Frame]) -> Vec<(Option<i64>, String, Value)> {
    frames
        .iter()
        .map(|frame| {
            let mut data: Value = serde_json::from_str(&frame.data).expect("frame data");
            if let Some(object) = data.as_object_mut() {
                object.remove("turn_id");
            }
            (frame.id, frame.event.clone(), data)
        })
        .collect()
}

pub(super) fn status_of_end(frames: &[Frame]) -> String {
    let last = frames.last().expect("frames");
    assert_eq!(last.event, "turn_end");
    serde_json::from_str::<Value>(&last.data).expect("data")["status"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Checks the writer authority, which the event log calls before every write.
/// It waits for `gate`, then answers `Err` when `fail` is set.
#[derive(Debug)]
pub(super) struct GatedOwnership {
    gate: Arc<AtomicBool>,
    fail: bool,
}

impl otto_session::WriterOwnership for GatedOwnership {
    fn check(&self) -> Result<(), String> {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !self.gate.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        if self.fail {
            Err("lease lost".to_string())
        } else {
            Ok(())
        }
    }

    fn release(&self) -> Result<(), String> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_logged_turn_streams_the_frames_of_an_in_memory_turn() {
    let memory = Harness::with(options(false));
    let memory_id = memory.create().await;
    let (_, in_memory) = run_streamed_turn(&memory, &memory_id, "hi").await;

    let logged = Harness::with(options(true));
    let logged_id = logged.create().await;
    let (turn_id, from_log) = run_streamed_turn(&logged, &logged_id, "hi").await;

    assert_eq!(shape(&from_log), shape(&in_memory));
    let ids: Vec<Option<i64>> = from_log.iter().map(|frame| frame.id).collect();
    let expected: Vec<Option<i64>> = (0..from_log.len() as i64).map(Some).collect();
    assert_eq!(ids, expected);
    assert_eq!(from_log[0].event, "user_message");
    assert_eq!(status_of_end(&from_log), turn::TURN_OK);
    // The events are in a segment of the session's event log, not only in memory.
    let segments: Vec<_> = std::fs::read_dir(events_directory(&logged, &logged_id))
        .expect("event log directory")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(segments, vec![format!("0000000000000001.{turn_id}.jsonl")]);
    assert!(!events_directory(&memory, &memory_id).exists());
    assert_eq!(
        memory
            .server
            .lookup(&memory_id)
            .expect("session")
            .events
            .append_count(),
        0,
        "a session without a file never writes a segment"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_and_last_event_id_resume_from_the_log() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (turn_id, all) = run_streamed_turn(&harness, &id, "hi").await;
    assert!(all.len() > 4, "{} frames", all.len());

    let (status, after) = events_of(&harness, &id, &turn_id, "?after=1", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after, all[2..]);

    let (_, resumed) = events_of(&harness, &id, &turn_id, "", &[("last-event-id", b"2")]).await;
    assert_eq!(resumed, all[3..]);

    let (_, past_the_end) = events_of(
        &harness,
        &id,
        &turn_id,
        &format!("?after={}", all.len() - 1),
        &[],
    )
    .await;
    assert!(past_the_end.is_empty());

    let reply = harness
        .send(
            "GET",
            &format!("/v1/sessions/{id}/turns/{turn_id}/events?after=x"),
            None,
        )
        .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_earlier_turn_stays_readable_after_a_later_turn_ran() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let (first_id, first) = run_streamed_turn(&harness, &id, "one").await;
    let (second_id, second) = run_streamed_turn(&harness, &id, "two").await;
    assert_ne!(first_id, second_id);

    let (status, again) = events_of(&harness, &id, &first_id, "", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again, first);
    let (_, latest) = events_of(&harness, &id, &second_id, "", &[]).await;
    assert_eq!(latest, second);

    // The summary stays in memory only, as for every turn but the latest.
    let summary = harness
        .send("GET", &format!("/v1/sessions/{id}/turns/{first_id}"), None)
        .await;
    assert_eq!(summary.status, StatusCode::NOT_FOUND);

    // An id that is not a turn id, and one without a segment, are unknown.
    for unknown in ["not-a-turn", "..", STOPPED_TURN] {
        let reply = harness
            .send(
                "GET",
                &format!("/v1/sessions/{id}/turns/{unknown}/events"),
                None,
            )
            .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{unknown}");
        assert!(reply.body.contains("turn not found"), "{}", reply.body);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_events_of_a_turn_survive_the_eviction_of_its_session() {
    let harness = Harness::with(HarnessOptions {
        session_idle_timeout: Some(Duration::ZERO),
        ..options(true)
    });
    let id = harness.create().await;
    let (turn_id, frames) = run_streamed_turn(&harness, &id, "hi").await;
    harness.wait_turn_done(&id, &turn_id).await;

    assert_eq!(harness.server.sweep_idle_sessions().await, vec![id.clone()]);
    assert!(harness.server.lookup(&id).is_none());

    // The next request opens the session again; its memory holds no turn.
    let (status, replayed) = events_of(&harness, &id, &turn_id, "", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replayed, frames);
    let (_, resumed) = events_of(&harness, &id, &turn_id, "?after=2", &[]).await;
    assert_eq!(resumed, frames[3..]);
    let summary = harness
        .send("GET", &format!("/v1/sessions/{id}/turns/{turn_id}"), None)
        .await;
    assert_eq!(summary.status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_stopped_mid_flight_ends_interrupted_after_a_restart() {
    let mut harness = Harness::with(options(true));
    let id = harness.create().await;
    let (turn_id, finished) = run_streamed_turn(&harness, &id, "hi").await;

    // What a process that stopped mid-turn leaves: a newer segment with two
    // records and no `turn_end`.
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

    let (status, frames) = events_of(&harness, &id, STOPPED_TURN, "", &[]).await;
    assert_eq!(status, StatusCode::OK);
    let kinds: Vec<&str> = frames.iter().map(|frame| frame.event.as_str()).collect();
    assert_eq!(kinds, ["user_message", "text_delta", "turn_end"]);
    assert_eq!(status_of_end(&frames), "interrupted");
    // The turn that finished before the stop is unchanged.
    let (_, before) = events_of(&harness, &id, &turn_id, "", &[]).await;
    assert_eq!(before, finished);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reader_gets_no_event_before_its_append_returned() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let gate = Arc::new(AtomicBool::new(false));
    session.events.set_ownership(Arc::new(GatedOwnership {
        gate: Arc::clone(&gate),
        fail: false,
    }));

    let response = post_turn(&harness, &id, "hi", false).await;
    let turn_id = turn_header(&response);
    let mut reader = SseReader::new(response);
    // The turn runs to its end, but the first append waits in the authority
    // check, so no record is durable and the reader has nothing.
    harness.wait_turn_done(&id, &turn_id).await;
    let early = tokio::time::timeout(Duration::from_millis(300), reader.next()).await;
    assert!(
        early.is_err(),
        "a frame arrived before any record was durable"
    );

    gate.store(true, Ordering::SeqCst);
    let first = tokio::time::timeout(Duration::from_secs(10), reader.next())
        .await
        .expect("a frame after the append")
        .expect("frame");
    assert_eq!(first.event, "user_message");
    let rest = tokio::time::timeout(Duration::from_secs(10), reader.all())
        .await
        .expect("the stream ended");
    assert_eq!(status_of_end(&rest), turn::TURN_OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_write_ends_the_stream_and_the_turn_still_finishes() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    session.events.set_ownership(Arc::new(GatedOwnership {
        gate: Arc::new(AtomicBool::new(true)),
        fail: true,
    }));

    let (turn_id, frames) = run_streamed_turn(&harness, &id, "hi").await;
    // Nothing was durable, so the stream ends without frames.
    assert!(frames.is_empty(), "{frames:?}");
    let summary = harness.wait_turn_done(&id, &turn_id).await;
    assert_eq!(summary["status"], turn::TURN_OK, "{summary}");
    assert_eq!(summary["text"], "alphabetagamma");

    let logged = harness.logged();
    assert_eq!(logged.matches("event_log_failed").count(), 1, "{logged}");
    assert!(logged.contains(&turn_id), "{logged}");
    assert!(logged.contains("lease lost"), "{logged}");
    let metrics = harness.metrics_body().await;
    assert!(
        metrics.contains("otto_event_log_failures_total 1"),
        "{metrics}"
    );
    // The reader of a failed turn ends at once when it reconnects.
    let (status, again) = events_of(&harness, &id, &turn_id, "", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(again.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_pending_queue_fails_the_log_but_not_the_turn() {
    let harness = Harness::with(options(true));
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    // Every event is larger than one byte, so the first one overflows.
    session.events.set_pending_limit(1);

    let (turn_id, frames) = run_streamed_turn(&harness, &id, "hi").await;
    assert!(frames.is_empty(), "{frames:?}");
    let summary = harness.wait_turn_done(&id, &turn_id).await;
    assert_eq!(summary["status"], turn::TURN_OK, "{summary}");
    assert_eq!(summary["text"], "alphabetagamma");

    let logged = harness.logged();
    assert_eq!(logged.matches("event_log_failed").count(), 1, "{logged}");
    assert!(logged.contains("pending queue"), "{logged}");
    assert!(
        harness
            .metrics_body()
            .await
            .contains("otto_event_log_failures_total 1")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sync_interval_batches_the_events_of_a_turn() {
    let mut batching = options(true);
    batching.event_sync_interval = Duration::from_millis(300);
    batching.script.deltas = (0..30).map(|index| format!("d{index}")).collect();
    let harness = Harness::with(batching);
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");

    let (_, frames) = run_streamed_turn(&harness, &id, "hi").await;
    assert_eq!(status_of_end(&frames), turn::TURN_OK);
    assert!(frames.len() > 30, "{} frames", frames.len());
    let appends = session.events.append_count();
    assert!(
        (1..=3).contains(&appends),
        "{appends} appends for {} events",
        frames.len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_queued_turn_canceled_before_it_starts_is_served_from_memory() {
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

    // The turn left the queue and was never the session's latest turn, so
    // only the response that accepted it still reaches its events.
    let frames = tokio::time::timeout(Duration::from_secs(10), SseReader::new(second).all())
        .await
        .expect("the stream ended");
    assert_eq!(frames.len(), 1);
    assert_eq!(status_of_end(&frames), turn::TURN_CANCELED);
    let (status, _) = events_of(&harness, &id, &second_id, "", &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a turn without a segment");
    gate.cancel();
    assert_eq!(ends_of(SseReader::new(first)).await.2, turn::TURN_OK);
    // The canceled turn never started, so it has no segment.
    let segments = std::fs::read_dir(events_directory(&harness, &id))
        .expect("event log directory")
        .count();
    assert_eq!(segments, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_earlier_turn_of_a_session_without_a_file_is_unknown() {
    let harness = Harness::with(options(false));
    let id = harness.create().await;
    let (first_id, first) = run_streamed_turn(&harness, &id, "one").await;
    let (_, _) = run_streamed_turn(&harness, &id, "two").await;
    assert_eq!(status_of_end(&first), turn::TURN_OK);
    let (status, _) = events_of(&harness, &id, &first_id, "", &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_record_without_a_type_ends_the_stream_and_is_logged_once() {
    let harness = Harness::with(HarnessOptions {
        session_idle_timeout: Some(Duration::ZERO),
        ..options(true)
    });
    let id = harness.create().await;
    let (turn_id, first) = run_streamed_turn(&harness, &id, "hi").await;
    assert!(!first.is_empty());
    harness.wait_turn_done(&id, &turn_id).await;
    {
        // A later segment whose second record has no `type` field.
        let log = EventLog::open(&session_file(&harness, &id), None, None).expect("open log");
        let mut writer = log.begin_segment(STOPPED_TURN).expect("begin segment");
        writer
            .append(&[
                br#"{"type":"user_message","text":"ok"}"#.to_vec(),
                br#"{"text":"no type"}"#.to_vec(),
                br#"{"type":"turn_end","status":"ok"}"#.to_vec(),
            ])
            .expect("append");
    }
    // The server's own log instance has not scanned that segment; the next
    // open of the session does.
    assert_eq!(harness.server.sweep_idle_sessions().await, vec![id.clone()]);

    let (status, frames) = events_of(&harness, &id, STOPPED_TURN, "", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(frames.len(), 1, "only the record before the malformed one");
    assert_eq!(frames[0].event, "user_message");
    assert_eq!(harness.logged().matches("event_log_read_failed").count(), 1);
}

/// Posts a turn and drops its response, so that no reader keeps the turn
/// alive and nothing waits for its events.
async fn start_unread_turn(harness: &Harness, session: &str, text: &str) -> String {
    turn_header(&post_turn(harness, session, text, false).await)
}

/// The frames of the same turn on a session without a file.
async fn in_memory_shape() -> Vec<(Option<i64>, String, Value)> {
    let memory = Harness::with(options(false));
    let id = memory.create().await;
    shape(&run_streamed_turn(&memory, &id, "hi").await.1)
}

pub(super) fn gated_ownership(gate: &Arc<AtomicBool>) -> Arc<GatedOwnership> {
    Arc::new(GatedOwnership {
        gate: Arc::clone(gate),
        fail: false,
    })
}

fn no_failure(metrics: &str) {
    assert!(
        !metrics.contains("otto_event_log_failures_total 1"),
        "{metrics}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_batch_of_a_turn_is_written_when_the_next_turn_starts() {
    let reference = in_memory_shape().await;
    let harness = Harness::with(HarnessOptions {
        event_sync_interval: Duration::from_millis(200),
        ..options(true)
    });
    let id = harness.create().await;
    // The first turn is dropped by the session as soon as the second begins,
    // while the interval still holds its last batch back.
    let first_id = start_unread_turn(&harness, &id, "hi").await;
    let second = post_turn(&harness, &id, "hi", true).await;
    let second_id = turn_header(&second);
    assert_ne!(first_id, second_id);
    let latest = tokio::time::timeout(Duration::from_secs(10), SseReader::new(second).all())
        .await
        .expect("the stream ended");
    assert_eq!(status_of_end(&latest), turn::TURN_OK);

    let (status, first) = events_of(&harness, &id, &first_id, "", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(status_of_end(&first), turn::TURN_OK);
    assert_eq!(shape(&first), reference);
    no_failure(&harness.metrics_body().await);
    assert!(!harness.logged().contains("event_log_failed"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_whose_last_events_are_not_durable_is_not_evicted() {
    let reference = in_memory_shape().await;
    let harness = Harness::with(HarnessOptions {
        session_idle_timeout: Some(Duration::ZERO),
        event_sync_interval: Duration::from_millis(200),
        ..options(true)
    });
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let gate = Arc::new(AtomicBool::new(false));
    session.events.set_ownership(gated_ownership(&gate));

    let turn_id = start_unread_turn(&harness, &id, "hi").await;
    harness.wait_turn_done(&id, &turn_id).await;
    // The turn is done, and its append waits in the authority check.
    assert!(session.events.logging());
    assert!(harness.server.sweep_idle_sessions().await.is_empty());
    assert!(harness.server.lookup(&id).is_some());

    gate.store(true, Ordering::SeqCst);
    assert!(session.events.settled(Duration::from_secs(10)).await);
    assert!(!session.events.logging());
    assert_eq!(harness.server.sweep_idle_sessions().await, vec![id.clone()]);

    let (status, frames) = events_of(&harness, &id, &turn_id, "", &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(shape(&frames), reference);
    no_failure(&harness.metrics_body().await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn archiving_right_after_a_turn_waits_for_its_events() {
    let harness = Harness::with(HarnessOptions {
        event_sync_interval: Duration::from_millis(200),
        ..options(true)
    });
    let id = harness.create().await;
    let session = harness.server.lookup(&id).expect("session");
    let gate = Arc::new(AtomicBool::new(false));
    session.events.set_ownership(gated_ownership(&gate));

    let turn_id = start_unread_turn(&harness, &id, "hi").await;
    harness.wait_turn_done(&id, &turn_id).await;
    assert!(session.events.logging());

    // The append is released while the request waits for it.
    let archive = format!("/v1/sessions/{id}/archive");
    let (reply, ()) = tokio::join!(harness.send("POST", &archive, None), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        gate.store(true, Ordering::SeqCst);
    });
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(!session.events.logging());
    no_failure(&harness.metrics_body().await);
    assert!(!harness.logged().contains("event_log_failed"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn closing_a_session_with_a_running_turn_writes_its_canceled_turn_end() {
    let (gate, mut gated_options) = gated();
    gated_options.persistent = true;
    gated_options.event_sync_interval = Duration::from_millis(200);
    let harness = Harness::with(gated_options);
    let id = harness.create().await;
    let turn_id = start_unread_turn(&harness, &id, "hi").await;
    // The provider holds the turn running until the gate or the cancellation.
    harness.provider.wait_started(1).await;

    let deleted = harness
        .send("DELETE", &format!("/v1/sessions/{id}"), None)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    gate.cancel();

    // The session is closed, so the segment is read as a file.
    let segment = events_directory(&harness, &id).join(format!("0000000000000001.{turn_id}.jsonl"));
    let text = std::fs::read_to_string(&segment).expect("segment file");
    let last: Value = serde_json::from_str(text.lines().last().expect("records")).expect("record");
    assert_eq!(last["type"], "turn_end", "{text}");
    assert_eq!(last["status"], turn::TURN_CANCELED, "{text}");
    no_failure(&harness.metrics_body().await);
    assert!(!harness.logged().contains("event_log_failed"));
}
