//! The writer of one segment.

use std::sync::Arc;

use otto_platform::fsops::files::JournalFile;

use super::error::EventLogError;
use super::offset::Offset;
use super::scan::is_turn_end;
use super::state::{INDEX_STRIDE, SegmentPhase, SparseIndex, WriterSlot};
use super::{Inner, MAX_RECORD_BYTES};

/// What a [`SegmentWriter`] can still do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriterState {
    /// Appends are accepted.
    Open,
    /// A `turn_end` record was written and synced; the segment is complete.
    Ended,
    /// An append failed; nothing more is written to the descriptor.
    Failed,
}

#[derive(Debug)]
enum Phase {
    Open(OpenSegment),
    Ended,
    Failed,
}

#[derive(Debug)]
struct OpenSegment {
    file: Box<dyn JournalFile>,
    /// Bytes written and synced: the durable end.
    len: u64,
    records: u64,
}

/// Appends records to the newest segment. Created by
/// `EventLog::begin_segment`; at most one exists per log that can
/// still append.
#[derive(Debug)]
pub struct SegmentWriter {
    log: Arc<Inner>,
    segment: u64,
    phase: Phase,
}

impl SegmentWriter {
    pub(super) fn new(log: Arc<Inner>, segment: u64, file: Box<dyn JournalFile>) -> Self {
        Self {
            log,
            segment,
            phase: Phase::Open(OpenSegment {
                file,
                len: 0,
                records: 0,
            }),
        }
    }

    /// The segment number.
    pub fn segment(&self) -> u64 {
        self.segment
    }

    pub fn state(&self) -> WriterState {
        match self.phase {
            Phase::Open(_) => WriterState::Open,
            Phase::Ended => WriterState::Ended,
            Phase::Failed => WriterState::Failed,
        }
    }

    /// Writes `records`, one compact JSON document each without a trailing
    /// newline, calls `sync_all` once, and then makes them readable. Returns
    /// the new durable end. When the last record has the type `turn_end`, the
    /// segment is ended and the writer accepts nothing more.
    ///
    /// Fails without writing when the authority check fails, when a record is
    /// empty, contains `\n` or is over [`MAX_RECORD_BYTES`], when a `turn_end`
    /// record is not the last of the batch, or when the batch would take the
    /// segment past [`super::MAX_SEGMENT_BYTES`]. Every failure, a failed write or
    /// sync included, leaves the writer in [`WriterState::Failed`] and the
    /// durable end where it was. An empty batch writes nothing.
    pub fn append(&mut self, records: &[Vec<u8>]) -> Result<Offset, EventLogError> {
        let result = match &mut self.phase {
            Phase::Ended => return Err(EventLogError::WriterEnded),
            Phase::Failed => return Err(EventLogError::WriterFailed),
            Phase::Open(open) => write_batch(&self.log, self.segment, open, records),
        };
        match result {
            Ok((offset, true)) => {
                self.leave(Phase::Ended, SegmentPhase::Ended);
                Ok(offset)
            }
            Ok((offset, false)) => Ok(offset),
            Err(error) => {
                self.leave(Phase::Failed, SegmentPhase::Abandoned);
                Err(error)
            }
        }
    }

    /// Drops the descriptor, which releases its lock, and frees the writer
    /// slot of the log.
    fn leave(&mut self, phase: Phase, segment_phase: SegmentPhase) {
        self.phase = phase;
        let mut state = self.log.lock();
        if let Some(info) = state.segments.get_mut(&self.segment) {
            info.phase = segment_phase;
        }
        if state.writer == WriterSlot::Active(self.segment) {
            state.writer = WriterSlot::Free;
        }
    }
}

impl Drop for SegmentWriter {
    /// A writer dropped before `turn_end` leaves the file as it is; the next
    /// `EventLog::open` ends the segment.
    fn drop(&mut self) {
        if matches!(self.phase, Phase::Open(_)) {
            self.leave(Phase::Failed, SegmentPhase::Abandoned);
        }
    }
}

/// Validates, writes and syncs one batch, then publishes the new durable
/// end. Returns the end and whether the batch ended the segment.
fn write_batch(
    log: &Inner,
    segment: u64,
    open: &mut OpenSegment,
    records: &[Vec<u8>],
) -> Result<(Offset, bool), EventLogError> {
    if records.is_empty() {
        return Ok((Offset::new(segment, open.len), false));
    }
    let mut ends_segment = false;
    let mut total = 0u64;
    for (index, record) in records.iter().enumerate() {
        if record.is_empty() {
            return Err(EventLogError::InvalidRecord("a record is empty"));
        }
        if record.contains(&b'\n') {
            return Err(EventLogError::InvalidRecord("a record contains a newline"));
        }
        if record.len() > MAX_RECORD_BYTES {
            return Err(EventLogError::InvalidRecord(
                "a record is over the size limit",
            ));
        }
        if is_turn_end(record) {
            if index + 1 != records.len() {
                return Err(EventLogError::InvalidRecord(
                    "a turn_end record is not the last of its batch",
                ));
            }
            ends_segment = true;
        }
        total += record.len() as u64 + 1;
    }
    if open.len + total > log.max_segment_bytes {
        return Err(EventLogError::SegmentFull);
    }
    if let Some(ownership) = &log.ownership {
        ownership.check().map_err(EventLogError::Ownership)?;
    }

    let mut buffer = Vec::with_capacity(total as usize);
    let mut new_positions = Vec::new();
    let mut position = open.len;
    let mut count = open.records;
    for record in records {
        if count.is_multiple_of(INDEX_STRIDE) {
            new_positions.push(position);
        }
        buffer.extend_from_slice(record);
        buffer.push(b'\n');
        position += record.len() as u64 + 1;
        count += 1;
    }
    open.file
        .write_all(&buffer)
        .map_err(EventLogError::io("write segment"))?;
    open.file
        .sync_all()
        .map_err(EventLogError::io("sync segment"))?;
    open.len = position;
    open.records = count;

    let mut state = log.lock();
    let info = state
        .segments
        .get_mut(&segment)
        .ok_or_else(|| EventLogError::Corrupt("the segment left the table".into()))?;
    info.end = position;
    if let SparseIndex::Built(index) = &mut info.index {
        index.positions.extend(new_positions);
        index.records = count;
    }
    if ends_segment {
        info.phase = SegmentPhase::Ended;
    }
    Ok((Offset::new(segment, position), ends_segment))
}
