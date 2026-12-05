//! Reading one turn's events as numbered frames.
//!
//! A frame is one event: its sequence number in the turn (counted from 0),
//! its type and its JSON text, which is what an SSE frame carries. A page is
//! the frames the next read returns and whether the stream is finished after
//! them. Frames come from memory ([`super::event_store`]) or from the turn's
//! segment in the session's event log, which [`read_log`] reads with one
//! blocking read of at most [`READ_CHUNK_BYTES`].

use std::sync::Arc;

use otto_platform::log::Logger;
use otto_session::event_log::{EventLog, ReadError, TurnChunk};
use serde::Deserialize;

/// The most record bytes one read of the log returns, unless a single record
/// is larger: a read returns at least one record when one is available.
pub(super) const READ_CHUNK_BYTES: usize = 1 << 20;

/// One event of a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventFrame {
    /// The event's index in the turn, counted from 0. The SSE `id:` field.
    pub sequence: u64,
    /// The event's `type`. The SSE `event:` field.
    pub event_type: String,
    /// The event as compact JSON. The SSE `data:` field.
    pub json: String,
}

/// What one read of a turn's events returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventPage {
    pub frames: Vec<EventFrame>,
    /// Nothing follows these frames: the stream ends after delivering them.
    pub finished: bool,
    /// Why the read stopped early, when a read or a record failed. The
    /// stream is then also `finished`. Holds no file path and no record
    /// content.
    pub failure: Option<String>,
}

impl EventPage {
    pub(super) fn empty(finished: bool) -> Self {
        Self {
            frames: Vec::new(),
            finished,
            failure: None,
        }
    }

    fn failed(frames: Vec<EventFrame>, failure: String) -> Self {
        Self {
            frames,
            finished: true,
            failure: Some(failure),
        }
    }
}

/// When a read of the log finishes the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadRule {
    /// The turn is still being written. The stream finishes after the
    /// `turn_end` record was delivered. A segment that does not exist yet
    /// holds nothing to deliver, and the stream waits for it.
    Live,
    /// No record will be added. The stream finishes after the last durable
    /// record, and a missing segment finishes it at once.
    Closed,
}

#[derive(Deserialize)]
struct TypeProbe {
    #[serde(rename = "type")]
    event_type: String,
}

/// Reads the frames of `turn_id` from sequence `after` onward. `log` of
/// `None` is a segment that was not created. Blocking file I/O runs on the
/// blocking thread pool.
pub(super) async fn read_log(
    log: Option<EventLog>,
    turn_id: &str,
    after: u64,
    rule: ReadRule,
) -> EventPage {
    let closed = rule == ReadRule::Closed;
    let Some(log) = log else {
        return EventPage::empty(closed);
    };
    let wanted = turn_id.to_string();
    let read =
        tokio::task::spawn_blocking(move || log.read_turn(&wanted, after, READ_CHUNK_BYTES)).await;
    let chunk = match read {
        Ok(Ok(chunk)) => chunk,
        Ok(Err(ReadError::NotFound)) => return EventPage::empty(closed),
        Ok(Err(error)) => return EventPage::failed(Vec::new(), error.to_string()),
        Err(_) => return EventPage::failed(Vec::new(), "the read task stopped".to_string()),
    };
    let (frames, malformed) = decode(&chunk);
    if let Some(reason) = malformed {
        return EventPage::failed(frames, reason);
    }
    let finished = match rule {
        ReadRule::Live => chunk.ended && chunk.at_end,
        ReadRule::Closed => chunk.at_end,
    };
    EventPage {
        frames,
        finished,
        failure: None,
    }
}

/// Splits the chunk into frames. A record that is not UTF-8 JSON with a
/// `type` field ends the decoding; the frames before it are returned with the
/// reason.
fn decode(chunk: &TurnChunk) -> (Vec<EventFrame>, Option<String>) {
    let mut frames = Vec::new();
    let records = chunk
        .bytes
        .split(|byte| *byte == b'\n')
        .filter(|record| !record.is_empty());
    for (index, record) in records.enumerate() {
        let sequence = chunk.first_sequence + index as u64;
        let Ok(probe) = serde_json::from_slice::<TypeProbe>(record) else {
            return (frames, Some(format!("record {sequence} has no type field")));
        };
        let Ok(json) = String::from_utf8(record.to_vec()) else {
            return (frames, Some(format!("record {sequence} is not UTF-8")));
        };
        frames.push(EventFrame {
            sequence,
            event_type: probe.event_type,
            json,
        });
    }
    (frames, None)
}

/// A turn that is no longer in memory but whose segment the event log still
/// holds. Its stream is finite: it returns the stored records and ends.
pub struct LoggedTurn {
    log: EventLog,
    turn_id: String,
    logger: Arc<Logger>,
    ids: Vec<(&'static str, String)>,
}

impl LoggedTurn {
    /// `ids` are the fields of the `event_log_read_failed` log line.
    pub fn new(
        log: EventLog,
        turn_id: String,
        logger: Arc<Logger>,
        ids: Vec<(&'static str, String)>,
    ) -> Self {
        Self {
            log,
            turn_id,
            logger,
            ids,
        }
    }

    /// The frames from sequence `after` onward, at most
    /// [`READ_CHUNK_BYTES`] of them. A failed read is logged once and
    /// finishes the stream.
    pub async fn read(&self, after: u64) -> EventPage {
        let page = read_log(
            Some(self.log.clone()),
            &self.turn_id,
            after,
            ReadRule::Closed,
        )
        .await;
        if let Some(error) = &page.failure {
            report_read_failure(&self.logger, self.ids.clone(), error.clone());
        }
        page
    }
}

/// Logs a failed read: the error text the event log returned, with the
/// turn's identifiers, and nothing else.
pub(super) fn report_read_failure(
    logger: &Logger,
    mut fields: Vec<(&'static str, String)>,
    error: String,
) {
    fields.push(("error", error));
    logger.error("event_log_read_failed", &fields);
}
