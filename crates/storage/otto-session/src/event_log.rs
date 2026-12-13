//! The durable event log of a session: one append-only file per started
//! turn, beside the session file.
//!
//! Layout: the session file `<id>.jsonl` has a sibling directory
//! `<id>.events/` holding one segment file `<segment>.<turn id>.jsonl` per
//! turn (see `naming.rs`). A record is one JSON document followed by `\n`.
//! An [`Offset`] names a segment and a byte position in it.
//!
//! Ownership: [`EventLog`] is a cloneable handle on shared state. At most
//! one [`SegmentWriter`] exists per log; it owns the open descriptor of the
//! newest segment and holds an exclusive advisory lock on it. Readers open
//! the segment files themselves.
//!
//! Concurrency: all methods are synchronous and may be called from any
//! thread; no thread is spawned. One mutex guards the segment table. The
//! writer changes the durable end of a segment only after `sync_all`
//! returned, so a reader that snapshots the table never reads bytes that a
//! host loss could remove.
//!
//! Reads: [`EventLog::read`] follows the offsets across segments;
//! [`EventLog::read_turn`] reads one turn by record sequence number;
//! [`EventLog::read_segment`] reads one segment by offset and never continues
//! in the next one, and [`EventLog::segment_end`] gives a segment's durable
//! end and whether it is ended.
//!
//! Errors: [`EventLogError`] for opening, starting a segment and appending,
//! [`ReadError`] for reads. A failed append puts the writer in the terminal
//! state [`WriterState::Failed`]; `sync_all` is never retried on the same
//! descriptor.
//!
//! Files are opened through the `fsops::files` contract (a pinned directory
//! handle, no symbolic link is followed, exclusive create with mode 0600).
//! The takeover of an unreleased epoch is in `lease::event_segment`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use otto_platform::fsops::PosixDriver;
use otto_platform::fsops::files::{FileDriver, FileRoot};

use crate::WriterOwnership;

mod begin;
mod error;
pub(crate) mod naming;
mod offset;
mod read;
mod recovery;
mod scan;
mod state;
mod writer;

#[cfg(test)]
mod tests;

pub use error::{EventLogError, ReadError};
pub use offset::{Offset, OffsetParseError};
pub use read::{ReadChunk, SegmentChunk, SegmentEnd, TurnChunk};
pub use writer::{SegmentWriter, WriterState};

pub(crate) use scan::complete_end;

use state::{Directory, LogState, WriterSlot};

/// The most bytes a segment holds: the limit of a session file.
pub const MAX_SEGMENT_BYTES: u64 = otto_core::session::MAX_SESSION_FILE_BYTES as u64;

/// The most bytes in one record, without its `\n`. The server holds at most
/// this many bytes of pending events per turn, so a larger record is a
/// producer error.
pub const MAX_RECORD_BYTES: usize = 8 << 20;

/// The event log of one session.
#[derive(Clone, Debug)]
pub struct EventLog {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    driver: Arc<dyn FileDriver>,
    /// The session directory, which holds the event log directory.
    parent: PathBuf,
    /// `<id>.events`.
    dir_name: String,
    ownership: Option<Arc<dyn WriterOwnership>>,
    /// Ended segments older than this are deleted when a segment begins.
    retention: Option<Duration>,
    /// [`MAX_SEGMENT_BYTES`]; a field so a test can lower it.
    max_segment_bytes: u64,
    state: Mutex<LogState>,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, LogState> {
        // Every update of the table is a plain assignment, so the table is
        // consistent even if a holder panicked.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl EventLog {
    /// Opens the event log of the session file `session_path`, which need not
    /// exist, and recovers the newest segment (see `recovery.rs`). The caller
    /// holds the session: another process must not write the log. The event
    /// log directory is created when the first segment begins. `ownership`
    /// is checked before every write; `retention` of `None` keeps every
    /// segment.
    pub fn open(
        session_path: &Path,
        ownership: Option<Arc<dyn WriterOwnership>>,
        retention: Option<Duration>,
    ) -> Result<Self, EventLogError> {
        Self::open_with_driver(Arc::new(PosixDriver), session_path, ownership, retention)
    }

    /// [`EventLog::open`] over `driver`, for tests that inject faults.
    pub fn open_with_driver(
        driver: Arc<dyn FileDriver>,
        session_path: &Path,
        ownership: Option<Arc<dyn WriterOwnership>>,
        retention: Option<Duration>,
    ) -> Result<Self, EventLogError> {
        Self::open_limited(
            driver,
            session_path,
            ownership,
            retention,
            MAX_SEGMENT_BYTES,
        )
    }

    fn open_limited(
        driver: Arc<dyn FileDriver>,
        session_path: &Path,
        ownership: Option<Arc<dyn WriterOwnership>>,
        retention: Option<Duration>,
        max_segment_bytes: u64,
    ) -> Result<Self, EventLogError> {
        let dir_path = naming::events_dir_path(session_path);
        let dir_name = dir_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                EventLogError::io("resolve directory")(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "session path has no UTF-8 file name",
                ))
            })?
            .to_owned();
        let parent = match session_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let mut directory = Directory::Absent;
        match driver.open_root(&parent) {
            Ok(root) => match root.open_directory(&dir_name) {
                Ok(opened) => {
                    let root: Arc<dyn FileRoot> = Arc::from(opened);
                    let mut segments = scan::scan_segments(root.as_ref())?;
                    if let Some((_, newest)) = segments.iter_mut().next_back() {
                        recovery::recover_newest(root.as_ref(), newest, ownership.as_deref())?;
                    }
                    directory = Directory::Present { root, segments };
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(EventLogError::io("open directory")(error)),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(EventLogError::io("open session directory")(error)),
        }
        Ok(Self {
            inner: Arc::new(Inner {
                driver,
                parent,
                dir_name,
                ownership,
                retention,
                max_segment_bytes,
                state: Mutex::new(LogState {
                    directory,
                    writer: WriterSlot::Free,
                    retention_error: None,
                }),
            }),
        })
    }

    /// The offset of the durable end of the newest segment. An empty log
    /// returns segment 1 position 0, where a read is valid and returns no
    /// records.
    pub fn tail(&self) -> Offset {
        let state = self.inner.lock();
        match state.newest() {
            Some((segment, info)) => Offset::new(segment, info.end),
            None => Offset::new(1, 0),
        }
    }

    /// The start of the oldest retained segment; segment 1 position 0 for an
    /// empty log.
    pub fn oldest(&self) -> Offset {
        let state = self.inner.lock();
        Offset::new(state.oldest().unwrap_or(1), 0)
    }

    /// The number of the retained segment of `turn_id`.
    pub fn turn_segment(&self, turn_id: &str) -> Option<u64> {
        if !naming::is_turn_id(turn_id) {
            return None;
        }
        let state = self.inner.lock();
        state
            .segments()?
            .iter()
            .find(|(_, info)| info.turn_id == turn_id)
            .map(|(segment, _)| *segment)
    }
}
