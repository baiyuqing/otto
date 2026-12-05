//! Reads of the session's event log for the stream routes.

use std::sync::Arc;

use otto_session::event_log::{Offset, ReadChunk, ReadError};

use super::query::Start;
use crate::Logger;
use crate::session_event_log::SessionEventLog;

/// Where an empty log starts and ends: segment 1, position 0.
const INITIAL: Offset = Offset::new(1, 0);

/// Why a read produced no answer.
#[derive(Debug)]
pub(super) enum Failure {
    /// `400 invalid_offset`.
    InvalidOffset,
    /// `410 offset_expired`.
    Expired,
    /// `500`; `event` is the log message, `error` holds no path.
    Internal { event: &'static str, error: String },
}

impl Failure {
    /// Logs an internal failure; the other kinds are the client's.
    pub(super) fn log(&self, log: &Logger, session_id: &str) {
        if let Self::Internal { event, error } = self {
            log.warn(
                event,
                &[
                    ("session_id", session_id.to_string()),
                    ("error", error.clone()),
                ],
            );
        }
    }
}

impl From<ReadError> for Failure {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Invalid => Self::InvalidOffset,
            ReadError::Expired => Self::Expired,
            ReadError::NotFound | ReadError::Io { .. } | ReadError::Corrupt(_) => Self::Internal {
                event: "event_log_read_failed",
                error: error.to_string(),
            },
        }
    }
}

/// One read: the offset it began at and what it returned.
#[derive(Debug)]
pub(super) struct Fetched {
    pub(super) start: Offset,
    pub(super) chunk: ReadChunk,
}

impl Fetched {
    fn empty_at(at: Offset) -> Self {
        Self {
            start: at,
            chunk: ReadChunk {
                bytes: Vec::new(),
                records: 0,
                next: at,
                up_to_date: true,
            },
        }
    }
}

/// Reads at most `max_bytes` of records from `start`. Blocking file I/O runs
/// on the blocking pool.
pub(super) async fn fetch(
    events: &Arc<SessionEventLog>,
    start: Start,
    max_bytes: usize,
) -> Result<Fetched, Failure> {
    let events = Arc::clone(events);
    tokio::task::spawn_blocking(move || fetch_blocking(&events, start, max_bytes))
        .await
        .map_err(|error| Failure::Internal {
            event: "event_log_read_failed",
            error: error.to_string(),
        })?
}

/// The offset after the last durable record.
pub(super) async fn tail(events: &Arc<SessionEventLog>) -> Result<Offset, Failure> {
    let events = Arc::clone(events);
    tokio::task::spawn_blocking(move || Ok(open(&events)?.map_or(INITIAL, |log| log.tail())))
        .await
        .map_err(|error| Failure::Internal {
            event: "event_log_open_failed",
            error: error.to_string(),
        })?
}

fn open(events: &SessionEventLog) -> Result<Option<otto_session::event_log::EventLog>, Failure> {
    events.open().map_err(|error| Failure::Internal {
        event: "event_log_open_failed",
        error: error.to_string(),
    })
}

fn fetch_blocking(
    events: &SessionEventLog,
    start: Start,
    max_bytes: usize,
) -> Result<Fetched, Failure> {
    let Some(log) = open(events)? else {
        // The session has no file yet: an empty log.
        return match start {
            Start::Oldest | Start::Now => Ok(Fetched::empty_at(INITIAL)),
            Start::At(at) if at == INITIAL => Ok(Fetched::empty_at(INITIAL)),
            Start::At(Offset { segment: 0, .. }) => Err(Failure::Expired),
            Start::At(_) => Err(Failure::InvalidOffset),
        };
    };
    let mut from = match start {
        Start::Oldest => log.oldest(),
        Start::Now => return Ok(Fetched::empty_at(log.tail())),
        Start::At(at) => at,
    };
    let began = from;
    loop {
        let chunk = log.read(from, max_bytes)?;
        // A read returns no records and a later `next` only when it ended at
        // the end of a segment whose successor holds data; read on from there.
        if chunk.records > 0 || chunk.up_to_date || chunk.next <= from {
            return Ok(Fetched {
                start: began,
                chunk,
            });
        }
        from = chunk.next;
    }
}
