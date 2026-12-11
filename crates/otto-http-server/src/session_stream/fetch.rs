//! Reads of the session's event log for the stream routes.

use std::sync::Arc;

use otto_session::event_log::{Offset, ReadChunk, ReadError, SegmentEnd};

use super::query::Start;
use crate::Logger;
use crate::session_event_log::SessionEventLog;

/// Where an empty log starts and ends: segment 1, position 0.
const INITIAL: Offset = Offset::new(1, 0);

/// What a stream reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    /// The whole event log; a read continues in the next segment.
    Session,
    /// One segment, the segment of a turn.
    Turn { segment: u64 },
}

/// Whether a response ends the stream. Only a turn stream closes: it ends
/// when the response reaches the end of an ended segment, which never gets
/// another record. A session stream is always `Open`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tail {
    Open,
    Closed,
}

impl Tail {
    fn of_segment(at_end: bool, ended: bool) -> Self {
        if at_end && ended {
            Self::Closed
        } else {
            Self::Open
        }
    }
}

/// Why a read produced no answer.
#[derive(Debug)]
pub(super) enum Failure {
    /// `404 not_found`: the segment of a turn stream is not retained.
    NotFound,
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
            ReadError::NotFound => Self::NotFound,
            ReadError::Io { .. } | ReadError::Corrupt(_) => Self::Internal {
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
    pub(super) tail: Tail,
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
            tail: Tail::Open,
        }
    }
}

/// Reads at most `max_bytes` of records from `start`. Blocking file I/O runs
/// on the blocking pool.
pub(super) async fn fetch(
    events: &Arc<SessionEventLog>,
    scope: Scope,
    start: Start,
    max_bytes: usize,
) -> Result<Fetched, Failure> {
    let events = Arc::clone(events);
    tokio::task::spawn_blocking(move || match scope {
        Scope::Session => fetch_session(&events, start, max_bytes),
        Scope::Turn { segment } => fetch_segment(&events, segment, start, max_bytes),
    })
    .await
    .map_err(|error| Failure::Internal {
        event: "event_log_read_failed",
        error: error.to_string(),
    })?
}

/// The number of the retained segment of `turn_id`. Blocking file I/O runs on
/// the blocking pool.
pub(super) async fn segment_of(
    events: &Arc<SessionEventLog>,
    turn_id: &str,
) -> Result<Option<u64>, Failure> {
    let events = Arc::clone(events);
    let turn_id = turn_id.to_string();
    tokio::task::spawn_blocking(move || {
        Ok(open(&events)?.and_then(|log| log.turn_segment(&turn_id)))
    })
    .await
    .map_err(|error| Failure::Internal {
        event: "event_log_open_failed",
        error: error.to_string(),
    })?
}

/// The offset after the last durable record of the scope, and whether the
/// stream is closed there.
pub(super) async fn end(
    events: &Arc<SessionEventLog>,
    scope: Scope,
) -> Result<(Offset, Tail), Failure> {
    let events = Arc::clone(events);
    tokio::task::spawn_blocking(move || match scope {
        Scope::Session => Ok((open(&events)?.map_or(INITIAL, |log| log.tail()), Tail::Open)),
        Scope::Turn { segment } => {
            let end = segment_end(&events, segment)?;
            Ok((end.end, Tail::of_segment(true, end.ended)))
        }
    })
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

/// The durable end of the turn's segment. Blocking.
fn segment_end(events: &SessionEventLog, segment: u64) -> Result<SegmentEnd, Failure> {
    open(events)?
        .and_then(|log| log.segment_end(segment))
        .ok_or(Failure::NotFound)
}

fn fetch_segment(
    events: &SessionEventLog,
    segment: u64,
    start: Start,
    max_bytes: usize,
) -> Result<Fetched, Failure> {
    let Some(log) = open(events)? else {
        return Err(Failure::NotFound);
    };
    let end = log.segment_end(segment).ok_or(Failure::NotFound)?;
    let from = match start {
        Start::Oldest => Offset::new(segment, 0),
        Start::Now => {
            let mut now = Fetched::empty_at(end.end);
            now.tail = Tail::of_segment(true, end.ended);
            return Ok(now);
        }
        Start::At(at) => at,
    };
    let read = log.read_segment(segment, from, max_bytes)?;
    Ok(Fetched {
        start: from,
        tail: Tail::of_segment(read.at_end, read.ended),
        chunk: ReadChunk {
            bytes: read.bytes,
            records: read.records,
            next: read.next,
            up_to_date: read.at_end,
        },
    })
}

fn fetch_session(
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
                tail: Tail::Open,
            });
        }
        from = chunk.next;
    }
}
