//! `live=sse`: the stream as server-sent events.
//!
//! One `data` event holds the records of one read as a JSON array, one record
//! per `data:` line. Every `data` event is followed by a `control` event; a
//! connection that begins at the tail sends a `control` event alone. After it
//! caught up the connection waits for the session's appends until its
//! lifetime ends, the server shuts down or the client disconnects.

use std::io;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::Response;
use otto_session::event_log::{Offset, ReadChunk};
use serde::Serialize;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::cursor::{stream_cursor, unix_seconds_now};
use super::fetch::fetch;
use super::query::Start;
use crate::Logger;
use crate::session_event_log::SessionEventLog;
use crate::status::StreamClient;

/// What one connection holds while it streams.
pub(super) struct Connection {
    pub(super) events: Arc<SessionEventLog>,
    pub(super) log: Arc<Logger>,
    pub(super) session_id: String,
    pub(super) cancel: CancellationToken,
    pub(super) max_read_bytes: usize,
    /// Subscribed before the first read.
    pub(super) appended: watch::Receiver<u64>,
    pub(super) deadline: Instant,
    /// Counts the connection in `otto_event_stream_clients` until dropped.
    pub(super) _client: StreamClient,
}

/// What the stream does next.
enum Step {
    /// Send the first read; a read without records sends a `control` event
    /// alone.
    Announce(ReadChunk),
    /// Read from the offset: the last read did not reach the tail.
    Read(Offset),
    /// The last read reached the tail: wait for an append, then read from the
    /// offset.
    Wait(Offset),
}

impl Step {
    /// The step after `chunk` was sent.
    fn after(chunk: &ReadChunk) -> Self {
        if chunk.up_to_date {
            Self::Wait(chunk.next)
        } else {
            Self::Read(chunk.next)
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Control {
    stream_next_offset: String,
    stream_cursor: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    up_to_date: Option<bool>,
}

/// The `data` event of `bytes`, records each followed by `\n`: a JSON array
/// with one record per line.
fn data_event(bytes: &[u8]) -> String {
    let records: Vec<&[u8]> = bytes
        .split(|byte| *byte == b'\n')
        .filter(|record| !record.is_empty())
        .collect();
    let mut event = String::from("event: data\ndata: [\n");
    for (index, record) in records.iter().enumerate() {
        event.push_str("data: ");
        event.push_str(&String::from_utf8_lossy(record));
        if index + 1 < records.len() {
            event.push(',');
        }
        event.push('\n');
    }
    event.push_str("data: ]\n\n");
    event
}

fn control_event(chunk: &ReadChunk) -> String {
    let control = Control {
        stream_next_offset: chunk.next.to_string(),
        stream_cursor: stream_cursor(unix_seconds_now(), None).to_string(),
        up_to_date: chunk.up_to_date.then_some(true),
    };
    let json = serde_json::to_string(&control).unwrap_or_default();
    format!("event: control\ndata: {json}\n\n")
}

/// The events for one read: a `data` event when it returned records, then a
/// `control` event. `always_control` sends the `control` event of a read
/// without records too.
fn events_of(chunk: &ReadChunk, always_control: bool) -> Option<String> {
    if chunk.records == 0 && !always_control {
        return None;
    }
    let mut out = String::new();
    if chunk.records > 0 {
        out.push_str(&data_event(&chunk.bytes));
    }
    out.push_str(&control_event(chunk));
    Some(out)
}

/// The streaming response; `first` is the read that decided the response
/// status.
pub(super) fn response(connection: Connection, first: ReadChunk) -> Response {
    let stream = futures_util::stream::unfold(
        (connection, Step::Announce(first)),
        |(mut connection, mut step)| async move {
            loop {
                if Instant::now() >= connection.deadline {
                    return None;
                }
                match step {
                    Step::Announce(chunk) => {
                        let out = events_of(&chunk, true).unwrap_or_default();
                        step = Step::after(&chunk);
                        return Some((Ok::<String, io::Error>(out), (connection, step)));
                    }
                    Step::Read(from) => {
                        let fetched = fetch(
                            &connection.events,
                            Start::At(from),
                            connection.max_read_bytes,
                        )
                        .await;
                        let chunk = match fetched {
                            Ok(fetched) => fetched.chunk,
                            Err(failure) => {
                                failure.log(&connection.log, &connection.session_id);
                                return None;
                            }
                        };
                        match events_of(&chunk, false) {
                            Some(out) => {
                                step = Step::after(&chunk);
                                return Some((Ok(out), (connection, step)));
                            }
                            None => step = Step::Wait(chunk.next),
                        }
                    }
                    Step::Wait(from) => {
                        tokio::select! {
                            changed = connection.appended.changed() => {
                                if changed.is_err() {
                                    return None;
                                }
                                step = Step::Read(from);
                            }
                            () = tokio::time::sleep_until(connection.deadline) => return None,
                            () = connection.cancel.cancelled() => return None,
                        }
                    }
                }
            }
        },
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CONNECTION, "keep-alive")
        .body(Body::from_stream(stream))
        .expect("static header values")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_event_is_a_json_array_of_the_records() {
        let event = data_event(b"{\"a\":1}\n{\"b\":2}\n");
        assert_eq!(
            event,
            "event: data\ndata: [\ndata: {\"a\":1},\ndata: {\"b\":2}\ndata: ]\n\n"
        );
        let payload: String = event
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .collect::<Vec<_>>()
            .join("\n");
        let parsed: serde_json::Value = serde_json::from_str(&payload).expect("valid JSON");
        assert_eq!(parsed.as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn up_to_date_is_present_only_at_the_tail() {
        let mut chunk = ReadChunk {
            bytes: Vec::new(),
            records: 0,
            next: Offset::new(1, 0),
            up_to_date: false,
        };
        assert!(!control_event(&chunk).contains("upToDate"));
        chunk.up_to_date = true;
        assert!(control_event(&chunk).contains("\"upToDate\":true"));
        assert!(events_of(&chunk, false).is_none());
    }
}
