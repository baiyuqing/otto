//! Reading records: by offset across segments, and by sequence number inside
//! the segment of one turn.

use std::io::SeekFrom;
use std::sync::Arc;

use otto_platform::fsops::files::{FileRoot, JournalOpen};

use super::EventLog;
use super::error::ReadError;
use super::naming::is_turn_id;
use super::offset::Offset;
use super::scan::{build_index, collect};
use super::state::{INDEX_STRIDE, LogState, SparseIndex};

/// Whole records read by [`EventLog::read`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadChunk {
    /// The records, each followed by `\n`.
    pub bytes: Vec<u8>,
    pub records: u64,
    /// Where the next read starts. When the chunk ends at the end of an ended
    /// segment, this is position 0 of the next segment.
    pub next: Offset,
    /// True when `next` is the tail the log had when the read began.
    pub up_to_date: bool,
}

/// Whole records of one turn read by [`EventLog::read_turn`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnChunk {
    /// The records, each followed by `\n`.
    pub bytes: Vec<u8>,
    /// The sequence number of the first returned record: its index in the
    /// segment, counted from 0.
    pub first_sequence: u64,
    pub count: u64,
    /// The segment is ended: its last record is `turn_end` or a later segment
    /// exists.
    pub ended: bool,
    /// The chunk reaches the durable end of the segment.
    pub at_end: bool,
}

/// Whole records of one segment read by [`EventLog::read_segment`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentChunk {
    /// The records, each followed by `\n`.
    pub bytes: Vec<u8>,
    pub records: u64,
    /// Where the next read starts: in the same segment, never in a later one.
    pub next: Offset,
    /// `next` is the durable end of the segment.
    pub at_end: bool,
    /// The segment is ended: its last record is `turn_end` or a later segment
    /// exists. An ended segment never gets another record.
    pub ended: bool,
}

/// The durable end of one segment and whether it is ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentEnd {
    pub end: Offset,
    /// As [`SegmentChunk::ended`].
    pub ended: bool,
}

/// Where a read starts and what to read, taken under the table lock.
struct Plan {
    dir: Arc<dyn FileRoot>,
    name: String,
    start: u64,
    end: u64,
    /// The segment after the one read, when there is one.
    successor: Option<u64>,
    segment: u64,
    tail: Offset,
}

impl EventLog {
    /// Reads whole records starting at `from`: up to `max_bytes`, but at
    /// least one record when one is available, and never past the durable end
    /// of the newest segment. A chunk lies in one segment. A read at the end
    /// of a segment with a later segment continues at position 0 of that
    /// segment.
    ///
    /// [`ReadError::Invalid`]: the position is not 0 and does not follow a
    /// `\n`, is beyond the durable end, or the segment is above the newest.
    /// [`ReadError::Expired`]: the segment is below the oldest retained one
    /// or was deleted.
    pub fn read(&self, from: Offset, max_bytes: usize) -> Result<ReadChunk, ReadError> {
        let plan = match self.plan_read(from)? {
            Ok(plan) => plan,
            Err(chunk) => return Ok(chunk),
        };
        let mut file = plan
            .dir
            .open_journal(&plan.name, JournalOpen::ReadOnly)
            .map_err(ReadError::io("open segment"))?;
        if plan.start > 0 {
            let mut before = [0u8; 1];
            file.seek(SeekFrom::Start(plan.start - 1))
                .and_then(|_| file.read_exact(&mut before))
                .map_err(ReadError::io("read segment"))?;
            if before[0] != b'\n' {
                return Err(ReadError::Invalid);
            }
        }
        let collected = collect(file.as_mut(), plan.start, plan.end, 0, max_bytes)
            .map_err(ReadError::io("read segment"))?;
        let position = plan.start + collected.bytes.len() as u64;
        let next = match plan.successor {
            Some(successor) if position == plan.end => Offset::new(successor, 0),
            _ => Offset::new(plan.segment, position),
        };
        Ok(ReadChunk {
            bytes: collected.bytes,
            records: collected.records,
            next,
            up_to_date: next >= plan.tail,
        })
    }

    /// The durable end of `segment` and whether it is ended; `None` when the
    /// segment is not retained. Needs no file access.
    pub fn segment_end(&self, segment: u64) -> Option<SegmentEnd> {
        let state = self.inner.lock();
        let info = state.segments.get(&segment)?;
        Some(SegmentEnd {
            end: Offset::new(segment, info.end),
            ended: state.is_ended(segment),
        })
    }

    /// Reads whole records of `segment` starting at `from`: up to
    /// `max_bytes`, but at least one record when one is available, and never
    /// past the durable end of that segment. Unlike [`EventLog::read`] a read
    /// at the end of the segment does not continue in a later one.
    ///
    /// [`ReadError::NotFound`]: the segment is not retained, including a
    /// segment deleted after the table lookup.
    /// [`ReadError::Invalid`]: `from` names another segment, the position is
    /// not 0 and does not follow a `\n`, or it is beyond the durable end.
    pub fn read_segment(
        &self,
        segment: u64,
        from: Offset,
        max_bytes: usize,
    ) -> Result<SegmentChunk, ReadError> {
        let (dir, name, end, ended) = {
            let state = self.inner.lock();
            let info = state.segments.get(&segment).ok_or(ReadError::NotFound)?;
            if from.segment != segment || from.position > info.end {
                return Err(ReadError::Invalid);
            }
            let ended = state.is_ended(segment);
            if from.position == info.end {
                return Ok(SegmentChunk {
                    bytes: Vec::new(),
                    records: 0,
                    next: from,
                    at_end: true,
                    ended,
                });
            }
            let dir = state
                .dir
                .clone()
                .ok_or_else(|| ReadError::Corrupt("segments exist without a directory".into()))?;
            (dir, info.name.clone(), info.end, ended)
        };
        let mut file = dir
            .open_journal(&name, JournalOpen::ReadOnly)
            .map_err(ReadError::io("open segment"))
            .map_err(not_found_after_delete)?;
        if from.position > 0 {
            let mut before = [0u8; 1];
            file.seek(SeekFrom::Start(from.position - 1))
                .and_then(|_| file.read_exact(&mut before))
                .map_err(ReadError::io("read segment"))
                .map_err(not_found_after_delete)?;
            if before[0] != b'\n' {
                return Err(ReadError::Invalid);
            }
        }
        let collected = collect(file.as_mut(), from.position, end, 0, max_bytes)
            .map_err(ReadError::io("read segment"))
            .map_err(not_found_after_delete)?;
        let position = from.position + collected.bytes.len() as u64;
        Ok(SegmentChunk {
            bytes: collected.bytes,
            records: collected.records,
            next: Offset::new(segment, position),
            at_end: position == end,
            ended,
        })
    }

    /// Validates `from` against the table and picks the segment to read.
    /// `Ok(Err(chunk))` is an answer that needs no file access.
    fn plan_read(&self, from: Offset) -> Result<Result<Plan, ReadChunk>, ReadError> {
        let state = self.inner.lock();
        let tail = tail_of(&state);
        let Some(oldest) = state.oldest() else {
            // An empty log accepts position 0 of segment 1.
            return match from {
                Offset { segment: 0, .. } => Err(ReadError::Expired),
                Offset {
                    segment: 1,
                    position: 0,
                } => Ok(Err(empty_chunk(from))),
                _ => Err(ReadError::Invalid),
            };
        };
        if from.segment < oldest {
            return Err(ReadError::Expired);
        }
        let newest = state.newest().map_or(oldest, |(segment, _)| segment);
        if from.segment > newest {
            return Err(ReadError::Invalid);
        }
        let Some(first) = state.segments.get(&from.segment) else {
            // Deleted by retention while later segments remain.
            return Err(ReadError::Expired);
        };
        if from.position > first.end {
            return Err(ReadError::Invalid);
        }
        // The end of a segment with a later segment is the start of that
        // one; skip the segments that hold no records.
        let (mut segment, mut info, mut start) = (from.segment, first, from.position);
        while start == info.end {
            let Some(next) = state.successor(segment) else {
                break;
            };
            segment = next;
            info = &state.segments[&next];
            start = 0;
        }
        if start == info.end {
            return Ok(Err(ReadChunk {
                bytes: Vec::new(),
                records: 0,
                next: Offset::new(segment, start),
                up_to_date: true,
            }));
        }
        let dir = state
            .dir
            .clone()
            .ok_or_else(|| ReadError::Corrupt("segments exist without a directory".into()))?;
        Ok(Ok(Plan {
            dir,
            name: info.name.clone(),
            start,
            end: info.end,
            successor: state.successor(segment),
            segment,
            tail,
        }))
    }

    /// Reads records of the turn `turn_id` starting at the record with
    /// sequence number `first_sequence` (the segment's records counted from
    /// 0), up to `max_bytes` but at least one record when one is available.
    /// A `first_sequence` past the last record returns no records.
    ///
    /// The log keeps the byte position of every 256th record, so a read seeks
    /// to the nearest one and skips at most 255 records. For a segment this
    /// process did not write, the first read scans the segment once to build
    /// those positions.
    ///
    /// [`ReadError::NotFound`]: no retained segment belongs to the turn.
    pub fn read_turn(
        &self,
        turn_id: &str,
        first_sequence: u64,
        max_bytes: usize,
    ) -> Result<TurnChunk, ReadError> {
        if !is_turn_id(turn_id) {
            return Err(ReadError::NotFound);
        }
        // The second pass runs after the index was built.
        for _ in 0..2 {
            match self.turn_lookup(turn_id, first_sequence)? {
                Lookup::Empty { ended } => {
                    return Ok(TurnChunk {
                        bytes: Vec::new(),
                        first_sequence,
                        count: 0,
                        ended,
                        at_end: true,
                    });
                }
                Lookup::Read {
                    dir,
                    name,
                    start,
                    end,
                    skip,
                    total,
                    ended,
                } => {
                    let mut file = dir
                        .open_journal(&name, JournalOpen::ReadOnly)
                        .map_err(ReadError::io("open segment"))
                        .map_err(not_found_after_delete)?;
                    let collected = collect(file.as_mut(), start, end, skip, max_bytes)
                        .map_err(ReadError::io("read segment"))
                        .map_err(not_found_after_delete)?;
                    return Ok(TurnChunk {
                        first_sequence,
                        count: collected.records,
                        ended,
                        at_end: first_sequence + collected.records >= total,
                        bytes: collected.bytes,
                    });
                }
                Lookup::Build { dir, name, end } => {
                    let mut file = dir
                        .open_journal(&name, JournalOpen::ReadOnly)
                        .map_err(ReadError::io("open segment"))
                        .map_err(not_found_after_delete)?;
                    let index = build_index(file.as_mut(), end)
                        .map_err(ReadError::io("scan segment"))
                        .map_err(not_found_after_delete)?;
                    let mut state = self.inner.lock();
                    if let Some(info) = state
                        .segments
                        .values_mut()
                        .find(|info| info.turn_id == turn_id && info.end == end)
                    {
                        info.index = SparseIndex::Built(index);
                    }
                }
            }
        }
        Err(ReadError::Corrupt(
            "the segment changed while it was indexed".into(),
        ))
    }

    fn turn_lookup(&self, turn_id: &str, first_sequence: u64) -> Result<Lookup, ReadError> {
        let state = self.inner.lock();
        let (segment, info) = state
            .segments
            .iter()
            .find(|(_, info)| info.turn_id == turn_id)
            .ok_or(ReadError::NotFound)?;
        let ended = state.is_ended(*segment);
        let dir = state
            .dir
            .clone()
            .ok_or_else(|| ReadError::Corrupt("segments exist without a directory".into()))?;
        let index = match &info.index {
            SparseIndex::Unbuilt => {
                return Ok(Lookup::Build {
                    dir,
                    name: info.name.clone(),
                    end: info.end,
                });
            }
            SparseIndex::Built(index) => index,
        };
        if first_sequence >= index.records {
            return Ok(Lookup::Empty { ended });
        }
        let start = *index
            .positions
            .get((first_sequence / INDEX_STRIDE) as usize)
            .ok_or_else(|| ReadError::Corrupt("the record index is short".into()))?;
        Ok(Lookup::Read {
            dir,
            name: info.name.clone(),
            start,
            end: info.end,
            skip: first_sequence % INDEX_STRIDE,
            total: index.records,
            ended,
        })
    }
}

/// What [`EventLog::turn_lookup`] found under the lock.
enum Lookup {
    Empty {
        ended: bool,
    },
    Read {
        dir: Arc<dyn FileRoot>,
        name: String,
        start: u64,
        end: u64,
        skip: u64,
        total: u64,
        ended: bool,
    },
    Build {
        dir: Arc<dyn FileRoot>,
        name: String,
        end: u64,
    },
}

/// A segment that disappears between the lookup and the open was deleted by
/// retention, which for a turn lookup means the turn is gone.
fn not_found_after_delete(error: ReadError) -> ReadError {
    match error {
        ReadError::Expired => ReadError::NotFound,
        other => other,
    }
}

fn tail_of(state: &LogState) -> Offset {
    match state.newest() {
        Some((segment, info)) => Offset::new(segment, info.end),
        None => Offset::new(1, 0),
    }
}

fn empty_chunk(at: Offset) -> ReadChunk {
    ReadChunk {
        bytes: Vec::new(),
        records: 0,
        next: at,
        up_to_date: true,
    }
}
