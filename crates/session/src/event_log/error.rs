//! Errors of the event log.

use std::io;

/// A failure to open the log, start a segment or append to one.
#[derive(Debug, thiserror::Error)]
pub enum EventLogError {
    /// A file operation failed. `op` names the step; the message holds no
    /// path.
    #[error("event log {op}: {source}")]
    Io {
        op: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("a turn id is 32 lowercase hexadecimal characters")]
    InvalidTurnId,
    #[error("an event segment writer is already open")]
    WriterActive,
    /// A retained segment already belongs to the turn id. Reads by turn id
    /// would return the older segment, so a second one is not created.
    #[error("the turn already has an event segment")]
    DuplicateTurn,
    /// The directory or a segment does not have the shape the writer
    /// produces.
    #[error("event log is inconsistent: {0}")]
    Corrupt(String),
    /// The segment ended with a `turn_end` record and accepts no more.
    #[error("the segment is ended")]
    WriterEnded,
    /// An earlier append failed; the writer accepts nothing more.
    #[error("the segment writer failed earlier")]
    WriterFailed,
    /// [`crate::WriterOwnership::check`] refused the write.
    #[error("the writer authority check failed: {0}")]
    Ownership(String),
    #[error("invalid record: {0}")]
    InvalidRecord(&'static str),
    /// The batch would take the segment past 256 MiB.
    #[error("the segment would exceed its size limit")]
    SegmentFull,
}

impl EventLogError {
    pub(super) fn io(op: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |source| Self::Io { op, source }
    }
}

/// Why a read returned no records.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    /// The offset is not on a record boundary, is beyond the durable end, or
    /// names a segment above the newest.
    #[error("the offset does not name a record boundary of the log")]
    Invalid,
    /// The offset is in a segment below the oldest retained one.
    #[error("the offset is in a segment that is no longer retained")]
    Expired,
    /// No retained segment belongs to the turn id.
    #[error("no retained segment belongs to the turn")]
    NotFound,
    #[error("event log {op}: {source}")]
    Io {
        op: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("event log is inconsistent: {0}")]
    Corrupt(String),
}

impl ReadError {
    pub(super) fn io(op: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |source| {
            if source.kind() == io::ErrorKind::NotFound {
                // The segment was deleted by retention after the read took
                // its snapshot.
                Self::Expired
            } else {
                Self::Io { op, source }
            }
        }
    }
}
