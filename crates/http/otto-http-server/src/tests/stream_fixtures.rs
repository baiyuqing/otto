//! Functions and constants the session stream and turn stream tests share.

use super::event_log_cases::events_directory;
use super::*;
use crate::session_event_log::StreamLimits;

/// The offset of an empty log.
pub(super) const FIRST: &str = "0000000000000001_0000000000000000";

pub(super) fn path(id: &str) -> String {
    format!("/v1/streams/sessions/{id}")
}

pub(super) async fn get(harness: &Harness, id: &str, query: &str) -> Reply {
    harness
        .send("GET", &format!("{}{query}", path(id)), None)
        .await
}

/// The JSON array of a `200` reply.
pub(super) fn messages(reply: &Reply) -> Vec<Value> {
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.json().as_array().expect("an array").clone()
}

/// The records of a turn as the turn's own event route returns them.
pub(super) fn frame_messages(frames: &[Frame]) -> Vec<Value> {
    frames
        .iter()
        .map(|frame| serde_json::from_str(&frame.data).expect("frame data"))
        .collect()
}

pub(super) fn set_limits(harness: &Harness, id: &str, change: impl FnOnce(&mut StreamLimits)) {
    let session = harness.server.lookup(id).expect("session");
    let mut limits = session.events.stream_limits();
    change(&mut limits);
    session.events.set_stream_limits(limits);
}

/// The offset at the end of segment `segment`, from the size of its file.
pub(super) fn end_of_segment(harness: &Harness, id: &str, segment: u64) -> String {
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

pub(super) fn has_header(reply: &Reply, name: &str) -> bool {
    reply.headers.contains_key(name)
}

pub(super) fn error_code(reply: &Reply) -> String {
    reply.json()["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Runs the future until it ends; fails the test after ten seconds.
pub(super) async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("finished in time")
}

/// Waits until a stream reader subscribed to the session's appends.
pub(super) async fn reader_subscribed(harness: &Harness, id: &str) {
    let session = harness.server.lookup(id).expect("session");
    while session.events.subscribed_readers() == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

pub(super) fn assert_guarded(reply: &Reply) {
    assert_eq!(reply.header("cache-control"), "no-store");
    assert_eq!(reply.header("x-content-type-options"), "nosniff");
}

pub(super) fn control_of(frame: &Frame) -> Value {
    assert_eq!(frame.event, "control");
    serde_json::from_str(&frame.data).expect("control data")
}

pub(super) fn data_of(frame: &Frame) -> Vec<Value> {
    assert_eq!(frame.event, "data");
    serde_json::from_str::<Value>(&frame.data)
        .expect("a JSON array")
        .as_array()
        .expect("an array")
        .clone()
}
